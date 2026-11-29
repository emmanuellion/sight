//! New versions, from the project's GitHub releases (public: no account, no developer
//! certificate). Fetched with curl, part of macOS, of Windows 10 and later and of most Linux
//! systems: files it writes carry no "downloaded from the Internet" mark, so neither Gatekeeper
//! nor SmartScreen stops the new version. Only HTTPS vouches for it, as for a download by hand.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

const RELEASES: &str = "https://github.com/emmanuellion/sight/releases";
/// The executable's extension, for the new and old copies beside it (Windows and Linux).
const EXE: &str = if cfg!(windows) { ".exe" } else { "" };

/// curl, without a console window popping up on Windows (link previews use it too).
pub(super) fn curl() -> Command {
    let mut c = Command::new("curl");
    c.args(["-fsSL", "--retry", "2"]);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // CREATE_NO_WINDOW
    c
}

/// "v0.12.3" → (0, 12, 3); a build past a tag ("v0.12.3-4-gabc") counts as that tag.
fn parse(v: &str) -> Option<(u32, u32, u32)> {
    let v = v.strip_prefix('v')?.split('-').next()?;
    let mut n = v.split('.').map(|p| p.parse().ok());
    Some((n.next()??, n.next()??, n.next()??))
}

/// `tag` comes after `current`. Never for a build with no tag behind it.
fn newer(tag: &str, current: &str) -> bool {
    matches!((parse(tag), parse(current)), (Some(t), Some(c)) if t > c)
}

/// The latest release's tag if it is newer than this build. None offline too.
pub fn check() -> Option<String> {
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    // The latest release's page redirects to its tag's: no API, no rate limit.
    let out = (curl().args(["--max-time", "15", "-o", null, "-w", "%{url_effective}"]))
        .arg(format!("{RELEASES}/latest"))
        .output()
        .ok()?;
    let url = String::from_utf8(out.stdout).ok()?;
    let tag = url.rsplit_once("/tag/")?.1.trim().to_string();
    newer(&tag, sight::VERSION).then_some(tag)
}

/// The new version, downloaded and checked, beside the running one: `new` takes the place of
/// `app`, which goes to `old`.
pub struct Staged {
    app: PathBuf,
    new: PathBuf,
    old: PathBuf,
}

/// Downloads `tag`'s app and puts it beside this one, ready to take its place. Slow (the
/// download); nothing changes for the running app, so the call can go on meanwhile.
pub fn prepare(tag: &str) -> Result<Staged, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let fetch = |asset: &str, to: &Path| -> Result<(), String> {
        let status = (curl().args(["--max-time", "600", "-o"]).arg(to))
            .arg(format!("{RELEASES}/download/{tag}/{asset}"))
            .status()
            .map_err(|e| format!("curl ne se lance pas ({e})"))?;
        status.success().then_some(()).ok_or_else(|| "téléchargement impossible".to_string())
    };
    if !cfg!(target_os = "macos") {
        // A running exe cannot be overwritten, but it can be renamed: see `swap`.
        let (asset, magic) = if cfg!(windows) { ("sight.exe", &b"MZ"[..]) } else { ("sight-linux", &b"\x7fELF"[..]) };
        let new = exe.with_extension(format!("new{EXE}"));
        fetch(asset, &new)?;
        let head = std::fs::read(&new).map_err(|e| e.to_string())?;
        if head.len() < 1 << 20 || !head.starts_with(magic) {
            let _ = std::fs::remove_file(&new);
            return Err("fichier reçu invalide".into());
        }
        // Linux: curl writes it without the right to run.
        #[cfg(unix)]
        std::fs::set_permissions(&new, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .map_err(|e| e.to_string())?;
        let old = exe.with_extension(format!("old{EXE}"));
        return Ok(Staged { app: exe, new, old });
    }
    // sight.app/Contents/MacOS/sight: the bundle is replaced as a whole, from the dmg.
    let app = exe.ancestors().nth(3).filter(|a| a.extension().is_some_and(|e| e == "app"));
    let app = app.ok_or("sight ne tourne pas depuis sight.app")?.to_path_buf();
    let tmp = std::env::temp_dir().join(format!("sight-maj-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let (dmg, mnt) = (tmp.join("sight.dmg"), tmp.join("mnt"));
    fetch("sight.dmg", &dmg)?;
    let run = |c: &mut Command| c.status().is_ok_and(|s| s.success());
    let attach = ["attach", "-nobrowse", "-readonly", "-mountpoint"];
    if !run(Command::new("hdiutil").args(attach).arg(&mnt).arg(&dmg)) {
        return Err("dmg illisible".into());
    }
    // Beside the old one: same disk, so `swap` is two renames. A folder we cannot write to
    // fails here, before anything stops.
    let new = app.with_extension("app.new");
    let _ = std::fs::remove_dir_all(&new);
    let copied = run(Command::new("ditto").arg(mnt.join("sight.app")).arg(&new));
    run(Command::new("hdiutil").args(["detach", "-quiet"]).arg(&mnt));
    let _ = std::fs::remove_dir_all(&tmp);
    // Signed as a whole (ad hoc): a bundle that does not verify is not complete.
    if !copied || !run(Command::new("codesign").arg("--verify").arg(&new)) {
        let _ = std::fs::remove_dir_all(&new);
        return Err("copie de la nouvelle version impossible (Applications en lecture seule ?)".into());
    }
    let old = app.with_extension("app.old");
    Ok(Staged { app, new, old })
}

/// Puts the new version in place and starts it: two renames, then the process ends. Returns
/// only on failure, the old version back in place.
pub fn swap(s: Staged) -> Result<(), String> {
    let remove = |p: &Path| match p.is_dir() {
        true => std::fs::remove_dir_all(p),
        false => std::fs::remove_file(p),
    };
    let _ = remove(&s.old);
    std::fs::rename(&s.app, &s.old).map_err(|e| e.to_string())?;
    if let Err(e) = std::fs::rename(&s.new, &s.app) {
        let _ = std::fs::rename(&s.old, &s.app);
        return Err(e.to_string());
    }
    if !cfg!(target_os = "macos") {
        // The old exe is still running: deleted at the next start (see `clean`).
        Command::new(&s.app).spawn().map_err(|e| e.to_string())?;
    } else {
        let _ = remove(&s.old);
        Command::new("open").arg("-n").arg(&s.app).spawn().map_err(|e| e.to_string())?;
    }
    std::process::exit(0);
}

/// What an update left behind: the old exe on Windows and Linux (it could not delete itself).
pub fn clean() {
    if !cfg!(target_os = "macos")
        && let Ok(exe) = std::env::current_exe()
    {
        let _ = std::fs::remove_file(exe.with_extension(format!("old{EXE}")));
    }
}

#[test]
fn versions_compare() {
    assert!(newer("v0.13.0", "v0.12.9"));
    assert!(newer("v0.12.10", "v0.12.9"));
    assert!(newer("v1.0.0", "v0.99.0"));
    assert!(!newer("v0.12.0", "v0.12.0"));
    assert!(!newer("v0.12.0", "v0.12.0-3-gabcdef")); // a build past the tag
    assert!(newer("v0.12.1", "v0.12.0-3-gabcdef"));
    assert!(!newer("v0.13.0", "abcdef")); // no tag behind it: built by hand, left alone
    assert!(!newer("latest", "v0.12.0"));
}
