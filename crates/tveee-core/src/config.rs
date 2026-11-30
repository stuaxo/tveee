//! tveee's config files: what only the user has (options, pairings,
//! favourite changes not on the TV yet), as TOML in `~/.config/tveee`, read
//! and written through serde. Each starts with a comment saying what it is.
//! (What's read from TVs is a cache, in `crate::store`.)

use crate::error::{Result, failed};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::path::{Path, PathBuf};

/// `name` in the config folder (`~/.config/tveee`), if there is one.
pub fn path(name: &str) -> Option<PathBuf> {
    Some(crate::dotenv::config_dir()?.join(name))
}

/// `text` as a `T`.
pub fn parse<T: DeserializeOwned>(text: &str) -> Result<T> {
    toml::from_str(text).or_else(|e| failed(e.to_string()))
}

/// The file at `path` as a `T`: its default when there's no file; when it
/// isn't valid TOML (edited by hand), the log says why and it's the default.
pub fn read<T: DeserializeOwned + Default>(path: &Path) -> T {
    let Ok(text) = std::fs::read_to_string(path) else { return T::default() };
    parse(&text).unwrap_or_else(|e| {
        crate::tlog!("{}: not read: {e}", path.display());
        T::default()
    })
}

/// `value` as TOML, after `# header`.
pub fn render<T: Serialize>(header: &str, value: &T) -> Result<String> {
    let body = toml::to_string(value).or_else(|e| failed(e.to_string()))?;
    Ok(format!("# {header}\n{body}"))
}

/// Write `value` to `path` (making its folder), after `# header`.
pub fn write<T: Serialize>(path: &Path, header: &str, value: &T) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, render(header, value)?)?;
    Ok(())
}

/// [`write()`], readable only by you (a password): it's made that way,
/// never readable by others for a moment.
pub fn write_private<T: Serialize>(path: &Path, header: &str, value: &T) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = render(header, value)?;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        opts.mode(0o600);
        // made before by something else: made private too
        if path.exists() {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        }
    }
    use std::io::Write;
    opts.open(path)?.write_all(text.as_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn round_trips_with_its_header() {
        let v: BTreeMap<String, bool> = BTreeMap::from([("fast-keys".into(), true), ("show-load".into(), false)]);
        let text = render("tveee options", &v).unwrap();
        assert_eq!(text, "# tveee options\nfast-keys = true\nshow-load = false\n");
        assert_eq!(parse::<BTreeMap<String, bool>>(&text).unwrap(), v);
        assert!(parse::<BTreeMap<String, bool>>("fast-keys = maybe").is_err());
    }

    #[test]
    fn a_bad_file_reads_as_the_default() {
        let dir = std::env::temp_dir().join(format!("tveee-config-test-{}", std::process::id()));
        let f = dir.join("x.toml");
        assert_eq!(read::<BTreeMap<String, bool>>(&f), BTreeMap::new());
        write(&f, "x", &BTreeMap::from([("a".to_string(), true)])).unwrap();
        assert_eq!(read::<BTreeMap<String, bool>>(&f).get("a"), Some(&true));
        std::fs::write(&f, "a = [").unwrap();
        assert_eq!(read::<BTreeMap<String, bool>>(&f), BTreeMap::new());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            write_private(&f, "secret", &BTreeMap::from([("key".to_string(), "x".to_string())])).unwrap();
            assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
