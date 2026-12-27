//! About the TV itself: what it is (make, model, Android, build), what it
//! has (memory, storage, screen) and how it's on the network. Read from its
//! properties; nothing is changed.

use crate::actions::{ActionDescriptor, Cx, Listing, Row};
use crate::error::Result;

const CAT: &str = "info";

/// One shell command, one `name=value` line for each thing.
const ABOUT_CMD: &str = "for k in ro.product.manufacturer ro.product.model ro.build.version.release ro.build.version.sdk \
ro.build.display.id ro.build.version.security_patch ro.product.cpu.abi; do echo \"$k=$(getprop $k)\"; done; \
echo \"name=$(settings get global device_name)\"; \
echo \"mem=$(grep MemTotal /proc/meminfo)\"; \
echo \"disk=$(df /data | tail -n 1)\"; \
echo \"size=$(wm size | tr '\\n' ' ')\"; \
echo \"density=$(wm density | tr '\\n' ' ')\"; \
echo \"up=$(cat /proc/uptime)\"; \
echo \"ip=$(ip -o -4 addr show scope global | tr -s ' ' | tr '\\n' ';')\"; \
echo \"wifi=$(dumpsys wifi | grep -m 1 'mWifiInfo')\"; \
echo \"mac=$(cat /sys/class/net/wlan0/address /sys/class/net/eth0/address 2>/dev/null | tr '\\n' ' ')\"";

/// The value of `key=` on its line of `out`, trimmed ("" when missing).
fn value<'a>(out: &'a str, key: &str) -> &'a str {
    out.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=')).map_or("", str::trim)
}

/// `Name: value,` in `s`: the value up to the next comma.
fn field<'a>(s: &'a str, name: &str) -> Option<&'a str> {
    let at = s.find(name)? + name.len();
    let rest = &s[at..];
    Some(rest[..rest.find(',').unwrap_or(rest.len())].trim()).filter(|v| !v.is_empty())
}

/// Kilobytes as "1.3 GB" (or MB).
fn size(kb: u64) -> String {
    if kb >= 1024 * 1024 { format!("{:.1} GB", kb as f64 / 1024.0 / 1024.0) } else { format!("{} MB", kb / 1024) }
}

fn uptime(secs: f64) -> String {
    let s = secs as u64;
    match (s / 86400, s / 3600 % 24, s / 60 % 60) {
        (0, 0, m) => format!("{m} min"),
        (0, h, m) => format!("{h} h {m} min"),
        (d, h, _) => format!("{d} d {h} h"),
    }
}

/// The lines to show, from what [`ABOUT_CMD`] printed: each `(what, value)`,
/// those the TV didn't say left out.
pub fn parse(out: &str) -> Vec<(&'static str, String)> {
    let v = |k| value(out, k);
    let mut rows: Vec<(&'static str, String)> = Vec::new();
    let mut add = |what, text: String| {
        if !text.trim().is_empty() {
            rows.push((what, text));
        }
    };
    add("name", v("name").replace("null", ""));
    add("model", format!("{} {}", v("ro.product.manufacturer"), v("ro.product.model")));
    let (release, sdk, patch) = (v("ro.build.version.release"), v("ro.build.version.sdk"), v("ro.build.version.security_patch"));
    if !release.is_empty() {
        let sdk = if sdk.is_empty() { String::new() } else { format!(" (SDK {sdk})") };
        let patch = if patch.is_empty() { String::new() } else { format!(", security patch {patch}") };
        add("android", format!("{release}{sdk}{patch}"));
    }
    add("build", v("ro.build.display.id").into());
    add("cpu", v("ro.product.cpu.abi").into());
    // "MemTotal:        1374236 kB"
    if let Some(kb) = v("mem").split_whitespace().nth(1).and_then(|n| n.parse().ok()) {
        add("memory", format!("{} in all", size(kb)));
    }
    // "/dev/block/dm-1  11534336  3936256  7598080  35% /data" (1K blocks)
    let disk: Vec<u64> = v("disk").split_whitespace().skip(1).take(3).filter_map(|n| n.parse().ok()).collect();
    if let [all, _, free] = disk[..] {
        add("storage", format!("{} in all, {} free", size(all), size(free)));
    }
    // "Physical size: 1920x1080" (and "Override size: ..." when changed)
    let screen = v("size").split("Physical size:").nth(1).map_or("", |s| s.split_whitespace().next().unwrap_or(""));
    let dpi = v("density").split("Physical density:").nth(1).map_or("", |s| s.split_whitespace().next().unwrap_or(""));
    if !screen.is_empty() {
        add("screen", if dpi.is_empty() { screen.into() } else { format!("{screen}, {dpi} dpi") });
    }
    // "2: wlan0    inet 192.168.1.19/24 brd ..."
    for line in v("ip").split(';').filter(|l| !l.trim().is_empty()) {
        let p: Vec<&str> = line.split_whitespace().collect();
        if let (Some(name), Some(addr)) = (p.get(1), p.get(3)) {
            add("address", format!("{addr} ({name})"));
        }
    }
    // "mWifiInfo SSID: Home, BSSID: ..., RSSI: -52, Link speed: 433Mbps, Frequency: 5180MHz, ..."
    let wifi = v("wifi");
    let signal: Vec<String> = [("SSID: ", ""), ("RSSI: ", " dBm"), ("Link speed: ", ""), ("Frequency: ", "")]
        .iter()
        .filter_map(|(n, unit)| field(wifi, n).filter(|x| *x != "<unknown ssid>").map(|x| format!("{x}{unit}")))
        .collect();
    // only when on wifi (wired, it says -127 dBm and -1Mbps): there's a name
    if field(wifi, "SSID: ").is_some_and(|n| !n.starts_with('<')) {
        add("wifi", signal.join(", "));
    }
    add("mac", v("mac").into());
    if let Some(s) = v("up").split_whitespace().next().and_then(|n| n.parse::<f64>().ok()) {
        add("up for", uptime(s));
    }
    rows
}

fn about(c: &Cx, _: &[String]) -> Result<Listing> {
    let out = c.tv.shell(&[ABOUT_CMD])?;
    let width = parse(&out).iter().map(|(w, _)| w.len()).max().unwrap_or(0);
    let rows = parse(&out).into_iter().map(|(what, text)| Row::new(format!("{what:<width$}  {text}"), "")).collect();
    Ok(Listing { rows, what: "details of the TV", ..Listing::default() })
}

pub fn actions() -> Vec<ActionDescriptor> {
    vec![
        ActionDescriptor::listing("info.about", CAT, "about the TV: model, Android, memory, screen, network", about)
            .cli("about", "", "about the TV: model, Android, memory, screen, network")
            .long(
                "What the TV is and has: its name, make and model, Android and build version,\nprocessor, memory and storage, screen size, network addresses, wifi signal and\nhow long it has been on. Read only: nothing on the TV is changed. Lines the TV\ndoesn't answer are left out. In 'tveee ui' it's in the commands (^p).",
            )
            .words(&["model", "info", "version", "android", "specs", "device", "details"]),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUT: &str = "ro.product.manufacturer=Philips\nro.product.model=QM163E\nro.build.version.release=8.0.0\n\
ro.build.version.sdk=26\nro.build.display.id=OPR2.170623.027\nro.build.version.security_patch=2020-06-05\nro.product.cpu.abi=arm64-v8a\n\
name=Living room\nmem=MemTotal:        1374236 kB\ndisk=/dev/block/dm-1  11534336  3936256  7598080  35% /data\n\
size=Physical size: 1920x1080 \ndensity=Physical density: 320 \nup=190000.12 1000.00\n\
ip=2: wlan0 inet 192.168.1.19/24 brd 192.168.1.255 scope global wlan0;\n\
wifi=mWifiInfo SSID: Home, BSSID: aa:bb, RSSI: -52, Link speed: 433Mbps, Frequency: 5180MHz, Net ID: 1\nmac=aa:bb:cc:dd:ee:ff \n";

    #[test]
    fn rows_say_what_the_tv_is() {
        let rows = parse(OUT);
        let get = |w: &str| rows.iter().find(|(k, _)| *k == w).map(|(_, v)| v.as_str());
        assert_eq!(get("model"), Some("Philips QM163E"));
        assert_eq!(get("android"), Some("8.0.0 (SDK 26), security patch 2020-06-05"));
        assert_eq!(get("memory"), Some("1.3 GB in all"));
        assert_eq!(get("storage"), Some("11.0 GB in all, 7.2 GB free"));
        assert_eq!(get("screen"), Some("1920x1080, 320 dpi"));
        assert_eq!(get("address"), Some("192.168.1.19/24 (wlan0)"));
        assert_eq!(get("wifi"), Some("Home, -52 dBm, 433Mbps, 5180MHz"));
        assert_eq!(get("up for"), Some("2 d 4 h"));
        assert_eq!(get("name"), Some("Living room"));
    }

    #[test]
    fn what_the_tv_does_not_say_is_left_out() {
        let wired = parse("wifi=mWifiInfo SSID: <unknown ssid>, RSSI: -127, Link speed: -1Mbps, Frequency: -1MHz, x");
        assert!(wired.is_empty(), "{wired:?}");
        let rows = parse("ro.product.manufacturer=Acme\nro.product.model=T1\nname=null\nwifi=\n");
        assert_eq!(rows, vec![("model", "Acme T1".to_string())]);
        assert!(parse("").is_empty());
    }
}
