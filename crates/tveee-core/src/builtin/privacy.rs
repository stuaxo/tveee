//! `privacy`: a read-only audit of what could be listening or watching on
//! the TV: whether it has a microphone or camera, what has been using one,
//! and whether any known ad, tracking or spying software is installed or
//! running. Nothing on the TV is changed, and nothing is sent to it that
//! shows on screen: it only reads (`dumpsys`, `pm list`, `ps`).

use crate::actions::{ActionDescriptor, Cx, Listing, Row};
use crate::error::Result;
use std::collections::{BTreeMap, BTreeSet};

const CAT: &str = "info";

/// Package names known for telemetry, ACR, voice and adware (see the file).
const SIGNATURES: &str = include_str!("privacy-signatures.txt");

/// What each part of the TV says, one after the other, between markers.
/// (The audio inputs are those attached now, the first section of the
/// audio policy: further down it lists every port the TV could have.)
const PRIVACY_CMD: &str = "echo @@features; pm list features | grep -iE 'microphone|camera|bluetooth'; \
echo @@inputs; dumpsys media.audio_policy | sed -n '/^- Available input devices/,/^- /p' | grep -E 'type:'; \
echo @@video; ls /dev/video* 2>/dev/null; \
echo @@remotes; getevent -i 2>/dev/null | grep 'name:'; \
echo @@bonded; dumpsys bluetooth_manager | grep -iE -A8 'bonded'; \
echo @@grants; dumpsys package | grep -E '^  Package \\[|android.permission.(RECORD_AUDIO|CAMERA): granted=true'; \
echo @@appops; dumpsys appops | grep -E '^    Package |RECORD_AUDIO: |CAMERA: '; \
echo @@packages; pm list packages; \
echo @@disabled; pm list packages -d; \
echo @@ps; ps -A; \
echo @@settings; for k in assistant voice_interaction_service voice_recognition_service; do echo \"$k=$(settings get secure $k)\"; done";

/// How worrying a finding is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Nothing to worry about.
    Ok,
    /// Worth knowing.
    Note,
    /// Look at this.
    Check,
}

impl Level {
    fn mark(self) -> &'static str {
        match self {
            Level::Ok => " ok  ",
            Level::Note => " ..  ",
            Level::Check => " !!  ",
        }
    }
}

/// One thing found: under a heading, how worrying, what.
#[derive(Debug, Clone, PartialEq)]
pub struct Finding {
    pub part: &'static str,
    pub level: Level,
    pub text: String,
}

fn find(part: &'static str, level: Level, text: impl Into<String>) -> Finding {
    Finding { part, level, text: text.into() }
}

/// The text between `@@name` and the next marker.
fn part<'a>(out: &'a str, name: &str) -> &'a str {
    let marker = format!("@@{name}\n");
    let Some(at) = out.find(&marker) else { return "" };
    let rest = &out[at + marker.len()..];
    // (the next marker straight after: nothing)
    if rest.starts_with("@@") {
        return "";
    }
    rest.find("\n@@").map_or(rest, |end| &rest[..=end])
}

/// "+1d0h39m2s170ms" in seconds.
pub fn age_secs(s: &str) -> Option<u64> {
    let s = s.trim().trim_start_matches('+');
    let (mut total, mut num, mut seen) = (0f64, String::new(), false);
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() {
            num.push(c);
            continue;
        }
        let mut unit = c.to_string();
        while chars.peek().is_some_and(char::is_ascii_alphabetic) {
            unit.push(chars.next()?);
        }
        let n: f64 = num.parse().ok()?;
        num.clear();
        total += n * match unit.as_str() {
            "d" => 86400.0,
            "h" => 3600.0,
            "m" => 60.0,
            "s" => 1.0,
            "ms" => 0.001,
            _ => return None,
        };
        seen = true;
    }
    seen.then_some(total as u64)
}

/// "3 days", "5 h", "20 min".
fn ago(secs: u64) -> String {
    match secs {
        0..=3599 => format!("{} min ago", secs / 60),
        3600..=86399 => format!("{} h ago", secs / 3600),
        86400..=172799 => "1 day ago".into(),
        _ => format!("{} days ago", secs / 86400),
    }
}

/// What a package did with the microphone or camera, from `dumpsys appops`.
#[derive(Debug, Clone, PartialEq)]
pub struct Use {
    pub package: String,
    pub op: &'static str,
    /// Seconds since it last did.
    pub ago: Option<u64>,
    /// Doing it now.
    pub running: bool,
}

pub fn parse_appops(text: &str) -> Vec<Use> {
    let mut package = String::new();
    let mut uses = Vec::new();
    for line in text.lines() {
        if let Some(p) = line.strip_prefix("    Package ") {
            package = p.trim_end_matches(':').to_string();
            continue;
        }
        let l = line.trim();
        let op = if l.starts_with("RECORD_AUDIO:") {
            "microphone"
        } else if l.starts_with("CAMERA:") {
            "camera"
        } else {
            continue;
        };
        // "RECORD_AUDIO: mode=0; time=+1d0h39m ago" (mode 0: allowed)
        if l.contains("mode=1") || l.contains("mode=2") || l.contains("mode=3") {
            continue;
        }
        let ago = l.split("time=").nth(1).and_then(|t| t.split_whitespace().next()).and_then(age_secs);
        uses.push(Use { package: package.clone(), op, ago, running: l.contains("running") });
    }
    uses
}

/// The packages `dumpsys package` says have the microphone or camera
/// permission granted: (package, which).
pub fn parse_grants(text: &str) -> Vec<(String, &'static str)> {
    let (mut package, mut got) = (String::new(), BTreeSet::new());
    for line in text.lines() {
        if let Some(p) = line.strip_prefix("  Package [") {
            package = p.split(']').next().unwrap_or("").to_string();
        } else if line.contains("RECORD_AUDIO") {
            got.insert((package.clone(), "microphone"));
        } else if line.contains("CAMERA") {
            got.insert((package.clone(), "camera"));
        }
    }
    got.into_iter().collect()
}

/// A line of `pm list packages`: the package.
fn packages(text: &str) -> BTreeSet<String> {
    text.lines().filter_map(|l| l.trim().strip_prefix("package:")).map(str::to_string).collect()
}

/// The processes (the last column of `ps -A`) that look like apps.
fn processes(text: &str) -> BTreeSet<String> {
    text.lines().skip(1).filter_map(|l| l.split_whitespace().last()).filter(|n| n.contains('.')).map(str::to_string).collect()
}

/// (kind, package or prefix, what it is) for each line of the file.
fn signatures() -> Vec<(&'static str, &'static str, &'static str)> {
    SIGNATURES
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let (kind, pkg) = (it.next()?, it.next()?);
            let what = l.trim_start()[kind.len()..].trim_start()[pkg.len()..].trim();
            Some((kind, pkg, what))
        })
        .collect()
}

/// Words in a package name that ads and tracking go by.
const KEYWORDS: &[&str] = &["telemetry", "tracker", "tracking", "analytics", "adservice", "adserver", "adsdk", "spyware", "stalkerware"];

fn keyword(package: &str) -> Option<&'static str> {
    let lower = package.to_lowercase();
    KEYWORDS.iter().copied().find(|k| lower.split('.').any(|seg| seg.contains(k)))
}

/// What the TV says, as findings.
pub fn audit(out: &str) -> Vec<Finding> {
    let mut f = Vec::new();

    // the hardware: a microphone Android knows of, or a camera
    let features = part(out, "features");
    let inputs = part(out, "inputs");
    let mic_inputs: Vec<&str> = inputs
        .lines()
        .filter_map(|l| l.split("AUDIO_DEVICE_IN_").nth(1))
        .map(|t| t.split_whitespace().next().unwrap_or(""))
        .filter(|t| {
            matches!(*t, "BUILTIN_MIC" | "WIRED_HEADSET" | "BLUETOOTH_SCO_HEADSET" | "BLUETOOTH_SCO_CARKIT" | "USB_DEVICE" | "USB_HEADSET" | "BLE_HEADSET")
        })
        .collect();
    let has_mic_feature = features.contains("android.hardware.microphone");
    if has_mic_feature || !mic_inputs.is_empty() {
        let what = if mic_inputs.is_empty() { "it says it has one".to_string() } else { mic_inputs.join(", ").to_lowercase().replace('_', " ") };
        f.push(find("hardware", Level::Check, format!("Android sees a microphone ({what})")));
    } else {
        let kinds: BTreeSet<&str> = inputs
            .lines()
            .filter_map(|l| l.split("AUDIO_DEVICE_IN_").nth(1))
            .map(|t| match t.split_whitespace().next().unwrap_or("") {
                "TV_TUNER" => "the tuner",
                "AUX_DIGITAL" => "HDMI",
                "LINE" => "line in",
                _ => "loopback",
            })
            .collect();
        let list = kinds.into_iter().collect::<Vec<_>>().join(", ");
        f.push(find("hardware", Level::Ok, format!("no microphone: Android's audio inputs are only {list}")));
    }
    if features.contains("android.hardware.camera") || !part(out, "video").trim().is_empty() {
        f.push(find("hardware", Level::Check, "Android sees a camera"));
    } else {
        f.push(find("hardware", Level::Ok, "no camera"));
    }

    // the remote: what plugs into or pairs with the TV
    let bonded = part(out, "bonded");
    let paired = bonded.lines().filter(|l| l.contains(':') && !l.to_lowercase().contains("bonded")).count();
    let names: Vec<String> = part(out, "remotes")
        .lines()
        .filter_map(|l| l.split('"').nth(1))
        .filter(|n| !n.starts_with("mtkinp") && !n.starts_with("virtual"))
        .map(str::to_string)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let voice: Vec<&String> = names.iter().filter(|n| ["voice", "mic", "audio", "assist"].iter().any(|w| n.to_lowercase().contains(w))).collect();
    if !voice.is_empty() {
        f.push(find(
            "remote",
            Level::Check,
            format!("an input device that sounds like a voice remote: {}", voice.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")),
        ));
    } else if !names.is_empty() {
        f.push(find("remote", Level::Ok, format!("its input devices ({}) send key presses; none looks like a microphone", names.join(", "))));
    }
    if paired > 0 {
        f.push(find(
            "remote",
            Level::Note,
            format!("{paired} Bluetooth device{} paired: a Bluetooth voice remote would be one of these", if paired == 1 { "" } else { "s" }),
        ));
    } else {
        f.push(find("remote", Level::Ok, "no Bluetooth devices paired, so no Bluetooth remote with a microphone"));
    }

    // who has used it: what Android recorded of each app
    let uses = parse_appops(part(out, "appops"));
    let grants = parse_grants(part(out, "grants"));
    let now: Vec<&Use> = uses.iter().filter(|u| u.running).collect();
    for u in &now {
        f.push(find("listening", Level::Check, format!("{} is using the {} right now", u.package, u.op)));
    }
    if now.is_empty() {
        f.push(find("listening", Level::Ok, "nothing is using the microphone or camera right now"));
    }
    let mut last: BTreeMap<(String, &str), Option<u64>> = BTreeMap::new();
    for u in uses.iter().filter(|u| !u.running) {
        let e = last.entry((u.package.clone(), u.op)).or_insert(u.ago);
        *e = match (*e, u.ago) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
    }
    for ((package, op), when) in &last {
        if let Some(secs) = when {
            let level = if *secs < 3600 {
                Level::Check
            } else if *secs < 7 * 86400 {
                Level::Note
            } else {
                continue;
            };
            f.push(find("listening", level, format!("{package} used the {op} {}", ago(*secs))));
        }
    }
    let allowed: BTreeSet<&str> = grants.iter().map(|(p, _)| p.as_str()).collect();
    if !allowed.is_empty() {
        let names = allowed.iter().copied().collect::<Vec<_>>().join(", ");
        f.push(find(
            "listening",
            Level::Note,
            format!("{} app{} allowed to use the microphone or camera: {names}", allowed.len(), if allowed.len() == 1 { " is" } else { "s are" }),
        ));
    }

    // known ad, tracking and spying software
    let installed = packages(part(out, "packages"));
    let off = packages(part(out, "disabled"));
    let running = processes(part(out, "ps"));
    let mut named: BTreeSet<&str> = BTreeSet::new();
    let say = |f: &mut Vec<Finding>, kind: &str, package: &str, what: &str| {
        let on = running.iter().any(|p| p == package || p.starts_with(&format!("{package}:")));
        let (level, state) = match (off.contains(package), on) {
            (_, true) => (Level::Check, "running now"),
            (true, false) => (Level::Ok, "installed but switched off"),
            (false, false) => (Level::Check, "installed and switched on"),
        };
        f.push(find("software", level, format!("{package} ({kind}): {what} - {state}")));
    };
    for (kind, prefix, what) in signatures() {
        for package in installed.iter().filter(|p| p.starts_with(prefix)) {
            named.insert(package);
            say(&mut f, kind, package, what);
        }
    }
    for package in installed.iter().filter(|p| !named.contains(p.as_str())) {
        if let Some(word) = keyword(package) {
            say(&mut f, &format!("named like '{word}'"), package, "not on the list");
        }
    }
    if !f.iter().any(|x| x.part == "software" && x.level == Level::Check) {
        f.push(find("software", Level::Ok, "none of the known ad, tracking, voice or spying packages is switched on"));
    }

    // the voice assistant settings
    let settings: BTreeMap<&str, &str> = part(out, "settings").lines().filter_map(|l| l.split_once('=')).collect();
    let set: Vec<String> = ["assistant", "voice_interaction_service", "voice_recognition_service"]
        .iter()
        .filter_map(|k| settings.get(k).filter(|v| !v.trim().is_empty() && **v != "null").map(|v| format!("{k} {v}")))
        .collect();
    if set.is_empty() {
        f.push(find("software", Level::Ok, "no voice assistant is set (assistant, voice interaction, voice recognition)"));
    } else {
        f.push(find("software", Level::Check, format!("voice assistant set: {}", set.join(", "))));
    }
    f
}

/// How many findings need a look.
pub fn to_check(findings: &[Finding]) -> usize {
    findings.iter().filter(|x| x.level == Level::Check).count()
}

fn privacy(c: &Cx, _: &[String]) -> Result<Listing> {
    let out = c.tv.shell(&[PRIVACY_CMD])?;
    let findings = audit(&out);
    let mut rows = Vec::new();
    let mut last = "";
    for x in &findings {
        if x.part != last {
            last = x.part;
            rows.push(Row::new(format!("{}:", x.part), ""));
        }
        rows.push(Row::new(format!("{}{}", x.level.mark(), x.text), x.part));
    }
    let n = to_check(&findings);
    let footer = if n == 0 {
        "Nothing to check. This reads what Android says; it can't see inside apps or the network.".to_string()
    } else {
        format!("{n} to check (!!). A match is a reason to look, not proof. This reads what Android says; it can't see inside apps or the network.")
    };
    Ok(Listing { rows, what: "privacy findings", footer, ..Listing::default() })
}

pub fn actions() -> Vec<ActionDescriptor> {
    vec![
        ActionDescriptor::listing("info.privacy", CAT, "privacy audit: microphones, cameras, tracking and ad software", privacy)
            .cli("privacy", "", "privacy audit: microphones, cameras, tracking and ad software")
            .long(
                "Looks for what could listen or watch: whether the TV has a microphone or\ncamera, whether the remote has one, which apps are allowed to use them and\nwhen they last did (and whether one is now), and whether any known ad,\ntracking, viewing-data or spying package is installed, switched on or\nrunning. Read only: nothing is changed and nothing shows on the TV.\n\nok: nothing to worry about   ..: worth knowing   !!: look at this\nA match is a reason to look, not proof. The packages are in\nprivacy-signatures.txt; 'tveee debloat' can switch some off (reversibly).",
            )
            .words(&["audit", "microphone", "mic", "camera", "spy", "adware", "tracking", "telemetry", "listening", "acr"]),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What this kind of TV says (a Philips Android TV 8: no microphone).
    const OUT: &str = "@@features\nfeature:android.hardware.bluetooth\nfeature:android.hardware.bluetooth_le\n\
@@inputs\n  - type: AUDIO_DEVICE_IN_TV_TUNER                        \n  - type: AUDIO_DEVICE_IN_AUX_DIGITAL                     \n  - type: AUDIO_DEVICE_IN_LINE                            \n  - type: AUDIO_DEVICE_IN_LOOPBACK                        \n\
@@video\n@@remotes\n  name:     \"virtual-search\"\n  name:     \"mtkinp_events\"\n  name:     \"TPV-RC6\"\n  name:     \"TPV-SMTRC\"\n\
@@bonded\n@@grants\n  Package [com.google.android.katniss] (4c0c1a7):\n      android.permission.RECORD_AUDIO: granted=true\n  Package [com.mubi] (4e79a9b):\n      android.permission.RECORD_AUDIO: granted=true\n\
@@appops\n    Package com.google.android.katniss:\n      RECORD_AUDIO: mode=0; time=+694d6h33m42s684ms ago\n    Package com.google.android.youtube.tv:\n      RECORD_AUDIO: mode=0; time=+1d0h39m10s489ms ago\n\
@@packages\npackage:com.google.android.katniss\npackage:org.droidtv.candeebug\npackage:org.droidtv.usagelogger\npackage:com.example.analytics.sdk\npackage:com.mubi\n\
@@disabled\npackage:org.droidtv.candeebug\n\
@@ps\nUSER PID PPID VSZ RSS WCHAN ADDR S NAME\nroot 1 0 1 1 x 0 S init\nu0_a23 900 1 1 1 x 0 S com.google.android.katniss\nu0_a9 910 1 1 1 x 0 S org.droidtv.usagelogger:svc\n\
@@settings\nassistant=null\nvoice_interaction_service=null\nvoice_recognition_service=\n";

    fn on(f: &[Finding], part: &str) -> Vec<(Level, String)> {
        f.iter().filter(|x| x.part == part).map(|x| (x.level, x.text.clone())).collect()
    }

    #[test]
    fn ages_are_read() {
        assert_eq!(age_secs("+1d0h39m2s170ms"), Some(86400 + 39 * 60 + 2));
        assert_eq!(age_secs("+22h25m51s122ms"), Some(22 * 3600 + 25 * 60 + 51));
        assert_eq!(age_secs("nonsense"), None);
    }

    #[test]
    fn a_tv_without_a_microphone_says_so() {
        let f = audit(OUT);
        let hw = on(&f, "hardware");
        assert_eq!(hw[0].0, Level::Ok);
        assert!(hw[0].1.contains("no microphone") && hw[0].1.contains("HDMI") && hw[0].1.contains("the tuner"), "{hw:?}");
        assert_eq!(hw[1], (Level::Ok, "no camera".into()));
        let remote = on(&f, "remote");
        assert!(remote.iter().any(|(l, t)| *l == Level::Ok && t.contains("TPV-RC6") && !t.contains("mtkinp")), "{remote:?}");
        assert!(remote.iter().any(|(_, t)| t.contains("no Bluetooth devices paired")));
    }

    #[test]
    fn a_microphone_or_voice_remote_is_flagged() {
        let with_mic = OUT.replace("AUDIO_DEVICE_IN_LINE", "AUDIO_DEVICE_IN_BUILTIN_MIC");
        assert_eq!(on(&audit(&with_mic), "hardware")[0].0, Level::Check);
        let voice = OUT.replace("TPV-SMTRC", "Remote Voice Input");
        assert!(on(&audit(&voice), "remote").iter().any(|(l, t)| *l == Level::Check && t.contains("Remote Voice Input")));
    }

    #[test]
    fn who_has_used_the_microphone() {
        let f = audit(OUT);
        let l = on(&f, "listening");
        assert!(l.iter().any(|(lv, t)| *lv == Level::Ok && t.contains("nothing is using")), "{l:?}");
        // a day ago is worth knowing, 694 days ago isn't listed
        assert!(l.iter().any(|(lv, t)| *lv == Level::Note && t.contains("youtube.tv used the microphone 1 day ago")), "{l:?}");
        assert!(!l.iter().any(|(_, t)| t.contains("katniss used")), "{l:?}");
        assert!(l.iter().any(|(_, t)| t.contains("2 apps are allowed") && t.contains("com.mubi")), "{l:?}");
        // one that's recording now, and one that did so minutes ago
        let now = OUT.replace("RECORD_AUDIO: mode=0; time=+1d0h39m10s489ms ago", "RECORD_AUDIO: mode=0; time=+0s ago (running)");
        assert!(on(&audit(&now), "listening").iter().any(|(l, t)| *l == Level::Check && t.contains("youtube.tv is using the microphone right now")));
        let recent = OUT.replace("+1d0h39m10s489ms ago", "+12m5s ago");
        assert!(on(&audit(&recent), "listening").iter().any(|(l, t)| *l == Level::Check && t.contains("used the microphone 12 min ago")));
    }

    #[test]
    fn known_software_is_found_installed_and_running() {
        let f = audit(OUT);
        let s = on(&f, "software");
        let says = |what: &str| s.iter().find(|(_, t)| t.starts_with(what)).cloned();
        // switched off: fine
        assert_eq!(says("org.droidtv.candeebug").map(|x| x.0), Some(Level::Ok));
        // running, though a process name has a suffix
        let usage = says("org.droidtv.usagelogger").expect("usage logger");
        assert!(usage.0 == Level::Check && usage.1.contains("running now"), "{usage:?}");
        // a voice app that's running
        assert!(says("com.google.android.katniss").is_some_and(|x| x.1.contains("running now")));
        // named like tracking, not on the list
        assert!(says("com.example.analytics.sdk").is_some_and(|x| x.1.contains("named like 'analytics'")), "{s:?}");
        // an ordinary app is not mentioned
        assert!(says("com.mubi").is_none());
        assert!(to_check(&f) >= 2);
    }

    #[test]
    fn a_clean_tv_has_nothing_to_check() {
        let clean =
            "@@features\n@@inputs\n  - type: AUDIO_DEVICE_IN_TV_TUNER\n@@packages\npackage:com.mubi\n@@disabled\n@@ps\nUSER NAME\n@@settings\nassistant=null\n";
        let f = audit(clean);
        assert_eq!(to_check(&f), 0, "{f:?}");
        assert!(on(&f, "software").iter().any(|(l, t)| *l == Level::Ok && t.contains("none of the known")));
    }

    #[test]
    fn the_list_of_names_reads() {
        let s = signatures();
        assert!(s.len() >= 10);
        assert!(s.iter().all(|(k, p, w)| ["telemetry", "voice", "acr", "adware"].contains(k) && p.contains('.') && !w.is_empty()), "{s:?}");
        assert_eq!(s.iter().find(|x| x.1 == "com.google.android.speech.pumpkin").map(|x| x.2), Some("on-device speech recogniser for the assistant"));
    }
}
