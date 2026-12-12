//! tveee's own settings (not the TV's): on/off options kept in
//! `~/.config/tveee/options.toml` as `name = true|false`, and a choice for
//! each vendor plugin in its `[plugins]` table (`kodi = false`; none:
//! decided by checking the TV).
//! Set from the UI's options dialog (`,`) or `tveee options`.

use crate::Ctx;
use crate::actions::ActionDescriptor;
use crate::error::{Result, failed, usage};
use std::sync::Mutex;

pub struct Opt {
    pub name: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    pub default: bool,
    /// Shown as a choice between two (off, on) rather than a tick.
    pub choices: Option<[&'static str; 2]>,
}

pub const SCROLL_ANIMATION: &str = "scroll-animation";
pub const FAST_KEYS: &str = "fast-keys";
pub const SHOW_PACKAGES: &str = "show-packages";
pub const LOW_BANDWIDTH: &str = "low-bandwidth";
pub const SHOW_LOAD: &str = "show-load";
pub const PREDICT_POSITION: &str = "predict-position";
pub const LIST_SYNC: &str = "list-sync-folder";
pub const SHOW_SIGNAL: &str = "show-connection-strength";
pub const SKIP_PLAYBACK_SEARCH: &str = "skip-playback-search";
pub const PREFETCH_YOUTUBE: &str = "prefetch-youtube-links";
pub const IPLAYER_PROFILE: &str = "iplayer-open-current-profile";
pub const CONFIRM_PASTE: &str = "confirm-paste";

pub const OPTIONS: &[Opt] = &[
    Opt { name: SCROLL_ANIMATION, label: "scroll animations", help: "Slide the guide through time, rather than jump", default: true, choices: None },
    Opt { name: FAST_KEYS, label: "fast keys", help: "Send keys straight to the TV. Off uses Android's slower input command", default: true, choices: None },
    Opt { name: SHOW_PACKAGES, label: "package names", help: "Show package names in the launcher. Toggle with #", default: false, choices: None },
    Opt {
        name: LOW_BANDWIDTH,
        label: "update frequency",
        help: "Read the TV every second, or every 4 seconds to save bandwidth",
        default: false,
        choices: Some(["responsive", "low bandwidth"]),
    },
    Opt { name: PREDICT_POSITION, label: "predict position", help: "Move the progress bar between reads", default: true, choices: None },
    Opt { name: LIST_SYNC, label: "sync folder", help: "Open Kodi folders on the TV as you browse. Toggle with Ctrl+S", default: false, choices: None },
    Opt { name: SHOW_LOAD, label: "load & memory", help: "Show the TV's load and free memory", default: true, choices: None },
    Opt { name: SHOW_SIGNAL, label: "connection strength", help: "Display connection quality to the TV", default: true, choices: None },
    Opt {
        name: SKIP_PLAYBACK_SEARCH,
        label: "don't search playback-only apps",
        help: "Leave out apps whose search only opens a player (NetTV recommendations)",
        default: true,
        choices: None,
    },
    Opt {
        name: PREFETCH_YOUTUBE,
        label: "prefetch YouTube links in the background",
        help: "Read a video's chapters and links when it starts, so its list opens at once (yt-dlp)",
        default: true,
        choices: None,
    },
    Opt {
        name: IPLAYER_PROFILE,
        label: "iPlayer profile page",
        help: "Show the profiles to choose from, or press OK on the highlighted one as iPlayer starts (while the ui runs)",
        default: false,
        choices: Some(["show profiles", "open current profile"]),
    },
    Opt {
        name: CONFIRM_PASTE,
        label: "ask before pasting",
        help: "Ask before text pasted into the ui is typed on the TV (in either mode)",
        default: true,
        choices: None,
    },
];

fn file() -> Option<std::path::PathBuf> {
    crate::config::path("options.toml")
}

/// The options file: the options, and the plugins' choices.
#[derive(serde::Serialize, Default)]
struct File {
    #[serde(flatten)]
    options: std::collections::BTreeMap<String, bool>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    plugins: std::collections::BTreeMap<String, bool>,
}

/// The file's options, then its plugins' choices (as `plugin.<name>`);
/// what isn't true or false is passed over (hand-edited), and a file that
/// isn't TOML has none (the log says why).
pub fn parse(text: &str) -> Vec<(String, bool)> {
    let table: toml::Table = crate::config::parse(text).unwrap_or_else(|e| {
        crate::tlog!("options: not read: {e}");
        toml::Table::new()
    });
    let mut all: Vec<(String, bool)> = table.iter().filter_map(|(k, v)| Some((k.clone(), v.as_bool()?))).collect();
    if let Some(plugins) = table.get("plugins").and_then(toml::Value::as_table) {
        all.extend(plugins.iter().filter_map(|(k, v)| Some((format!("{PLUGIN}{k}"), v.as_bool()?))));
    }
    all
}

static SET: Mutex<Option<Vec<(String, bool)>>> = Mutex::new(None);

fn saved() -> Vec<(String, bool)> {
    let mut set = SET.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    set.get_or_insert_with(|| file().and_then(|f| std::fs::read_to_string(f).ok()).map(|t| parse(&t)).unwrap_or_default()).clone()
}

/// Whether option `name` is on (its default if it was never set).
pub fn get(name: &str) -> bool {
    let default = OPTIONS.iter().find(|o| o.name == name).is_some_and(|o| o.default);
    saved().iter().rev().find(|(k, _)| k == name).map_or(default, |(_, v)| *v)
}

/// Set option `name` and save every option.
pub fn set(name: &str, on: bool) -> Result<()> {
    if !OPTIONS.iter().any(|o| o.name == name) {
        return usage(format!("options: no option '{name}' (see 'tveee options')"));
    }
    let mut all = saved();
    all.retain(|(k, _)| k != name);
    all.push((name.to_string(), on));
    save(all)
}

/// The file's text for `all`: the options, then the plugin choices.
pub fn format(all: &[(String, bool)]) -> String {
    let mut f = File::default();
    for (k, v) in all {
        match k.strip_prefix(PLUGIN) {
            Some(p) => f.plugins.insert(p.to_string(), *v),
            None => f.options.insert(k.clone(), *v),
        };
    }
    crate::config::render("tveee options (tveee options, or , in the ui)", &f).unwrap_or_default()
}

fn save(all: Vec<(String, bool)>) -> Result<()> {
    let Some(f) = file() else { return failed("options: no config folder to save them in") };
    if let Some(dir) = f.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(f, format(&all))?;
    *SET.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(all);
    Ok(())
}

/// The prefix of a plugin's choice as kept here (`plugin.kodi`; the file's
/// `[plugins]` table).
const PLUGIN: &str = "plugin.";

/// The choice saved for vendor plugin `name`: on, off, or None (decided by
/// checking the TV).
pub fn plugin(name: &str) -> Option<bool> {
    let key = format!("{PLUGIN}{name}");
    saved().iter().rev().find(|(k, _)| *k == key).map(|(_, v)| *v)
}

/// Every plugin choice saved: name -> on.
pub fn plugin_choices() -> std::collections::HashMap<String, bool> {
    saved().into_iter().filter_map(|(k, v)| Some((k.strip_prefix(PLUGIN)?.to_string(), v))).collect()
}

/// Save a choice for vendor plugin `name` (None: back to checking the TV).
/// It applies from tveee's next start.
pub fn set_plugin(name: &str, choice: Option<bool>) -> Result<()> {
    let key = format!("{PLUGIN}{name}");
    let mut all = saved();
    all.retain(|(k, _)| *k != key);
    if let Some(on) = choice {
        all.push((key, on));
    }
    save(all)
}

/// A choice said: "on", "off", "auto".
pub fn choice_word(choice: Option<bool>) -> &'static str {
    match choice {
        Some(true) => "on",
        Some(false) => "off",
        None => "auto",
    }
}

fn options(c: &Ctx, args: &[String]) -> Result<()> {
    match args {
        [] => {
            let rows: Vec<(&str, String, &str)> = OPTIONS
                .iter()
                .map(|o| {
                    let on = get(o.name);
                    let value = match o.choices {
                        Some(c) => format!("{} ({})", if on { "on" } else { "off" }, c[usize::from(on)]),
                        None => (if on { "on" } else { "off" }).to_string(),
                    };
                    (o.name, value, o.help)
                })
                .collect();
            // columns as wide as their widest
            let name_w = rows.iter().map(|r| r.0.len()).max().unwrap_or(0);
            let value_w = rows.iter().map(|r| r.1.chars().count()).max().unwrap_or(0);
            for (name, value, help) in rows {
                println!("{name:<name_w$}  {value:<value_w$}  {help}");
            }
            println!("\nvendor plugins (tveee options plugin <name> on|off|auto; from the next start):");
            for p in c.plugins.iter().filter(|p| p.source != crate::plugin::Source::Builtin) {
                let now = if p.enabled { "on now" } else { "off now" };
                println!("  {:<16} {:<4} ({now})  {}", p.name, choice_word(plugin(p.name)), p.desc);
            }
            Ok(())
        }
        [p, name, v] if p == "plugin" => {
            let choice = match v.as_str() {
                "on" => Some(true),
                "off" => Some(false),
                "auto" => None,
                _ => return usage("usage: tveee options plugin <name> on|off|auto"),
            };
            match c.plugins.iter().find(|s| s.name == name) {
                None => return usage(format!("options: no plugin '{name}' (see 'tveee plugins')")),
                Some(s) if s.source == crate::plugin::Source::Builtin => return failed(format!("options: {name} is built in: always on")),
                Some(_) => {}
            }
            set_plugin(name, choice)?;
            println!("plugin {name}: {v} (from tveee's next start)");
            Ok(())
        }
        [name, v] => {
            let on = match v.as_str() {
                "on" => true,
                "off" => false,
                _ => return usage("usage: tveee options [<name> on|off]"),
            };
            set(name, on)?;
            println!("{name}: {v}");
            Ok(())
        }
        _ => usage("usage: tveee options [<name> on|off | plugin <name> on|off|auto]"),
    }
}

pub fn actions() -> Vec<ActionDescriptor> {
    vec![
        ActionDescriptor::terminal("options.options", "options", "tveee's own settings: list them, or set one", options)
            .cli("options", "[<name> on|off | plugin <name> on|off|auto]", "tveee's own settings: list them, or set one")
            .long(
                "Saved in ~/.config/tveee/options.toml. In the ui, ',' opens the same options.\n\
         \n\
         Vendor plugins (philips, kodi, youtube) are on when checking the TV finds\n\
         what they're for ('auto'); 'on' or 'off' fixes that, from tveee's next start.\n\
         TVEEE_PLUGINS outweighs it. Built-in plugins are always on.",
            ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_options() {
        let read = parse("# x\nscroll-animation = false\nother = true\nbad = \"maybe\"\n");
        assert_eq!(read, [("other".to_string(), true), ("scroll-animation".to_string(), false)]);
        // not TOML: none
        assert!(parse("scroll-animation=off").is_empty());
        assert!(OPTIONS.iter().any(|o| o.name == SCROLL_ANIMATION));
    }

    #[test]
    fn plugin_choices_kept_after_the_options() {
        let all = vec![("plugin.kodi".to_string(), false), (SCROLL_ANIMATION.to_string(), true), ("plugin.philips".to_string(), true)];
        let text = format(&all);
        assert_eq!(text.lines().skip(1).collect::<Vec<_>>(), ["scroll-animation = true", "", "[plugins]", "kodi = false", "philips = true"]);
        assert_eq!(parse(&text), [(SCROLL_ANIMATION.to_string(), true), ("plugin.kodi".to_string(), false), ("plugin.philips".to_string(), true)]);
        assert_eq!((choice_word(Some(true)), choice_word(Some(false)), choice_word(None)), ("on", "off", "auto"));
    }
}
