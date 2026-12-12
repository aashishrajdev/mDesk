//! Fetches a newer mDesk from GitHub, and takes its place.

use std::{fs, io, path::Path, process::Command};

use mdesk_core::Update;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager};

const LATEST: &str = "https://api.github.com/repos/aashishrajdev/mDesk/releases/latest";

/// How the name of the file for this computer ends.
fn ending() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "_aarch64.dmg",
        ("macos", _) => "_x64.dmg",
        ("windows", "x86_64") => "_x64-setup.exe",
        ("linux", "x86_64") if std::env::var_os("APPIMAGE").is_some() => "_amd64.AppImage",
        ("linux", "x86_64") => "_amd64.deb",
        _ => "for this computer",
    }
}

/// The version that is out, when it is newer than this one.
#[tauri::command(async)]
pub fn find_update() -> Result<Option<String>, String> {
    Ok(look()?.map(|u| u.version))
}

/// Installs the newest version, then starts it in place of this one.
#[tauri::command(async)]
pub fn install_update(app: AppHandle) -> Result<(), String> {
    let Some(update) = look()? else { return Ok(()) };
    // Only this user can write there, so nobody swaps the file after it was checked.
    let dir = app.path().app_cache_dir().map_err(text)?.join("update");
    if dir.exists() {
        fs::remove_dir_all(&dir).map_err(text)?;
    }
    fs::create_dir_all(&dir).map_err(text)?;
    let file = dir.join(format!("mDesk{}", ending()));
    curl(&["--output", &file.to_string_lossy(), &update.url])?;
    check(&file, &update)?;
    system::install(&file, &dir)?;
    crate::net::quit(&app);
    Ok(())
}

fn look() -> Result<Option<Update>, String> {
    let answer = curl(&["--max-time", "20", LATEST])?;
    mdesk_core::newer(&String::from_utf8_lossy(&answer), mdesk_core::version(), ending())
}

fn check(file: &Path, update: &Update) -> Result<(), String> {
    let mut sum = Sha256::new();
    io::copy(&mut fs::File::open(file).map_err(text)?, &mut sum).map_err(text)?;
    let sum: String = sum.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if sum == update.sha256 { Ok(()) } else { Err("The download is damaged. Try again.".into()) }
}

/// macOS and Windows have it, and so do most Linux systems. Like this, mDesk needs no web client of its own.
fn curl(args: &[&str]) -> Result<Vec<u8>, String> {
    let mut curl = Command::new("curl");
    curl.args(["--silent", "--show-error", "--location", "--proto", "=https", "--connect-timeout", "15"]).args(args);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut curl, 0x0800_0000); // no console window
    let out = curl.output().map_err(|e| format!("mDesk needs curl to look for updates: {e}"))?;
    if out.status.success() { Ok(out.stdout) } else { Err(format!("GitHub can't be reached. {}", String::from_utf8_lossy(&out.stderr).trim())) }
}

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[cfg(unix)]
fn run(program: &str, args: &[&std::ffi::OsStr]) -> Result<(), String> {
    let out = Command::new(program).args(args).output().map_err(|e| format!("{program}: {e}"))?;
    if out.status.success() { Ok(()) } else { Err(format!("{program}: {}", String::from_utf8_lossy(&out.stderr).trim())) }
}

/// Once this mDesk is gone: the new one needs its port.
#[cfg(unix)]
fn start_later(program: &str, what: &Path) -> Result<(), String> {
    let wait = r#"while kill -0 "$0" 2>/dev/null; do sleep 0.2; done; exec "$1" "$2""#;
    Command::new("sh").args(["-c", wait, &std::process::id().to_string(), program]).arg(what).spawn().map(drop).map_err(text)
}

#[cfg(target_os = "macos")]
mod system {
    use super::*;

    pub fn install(dmg: &Path, dir: &Path) -> Result<(), String> {
        let exe = std::env::current_exe().map_err(text)?;
        let app = exe.ancestors().find(|p| p.extension().is_some_and(|e| e == "app")).ok_or("This copy of mDesk can't update itself.")?;
        replace(dmg, dir, app)?;
        start_later("open", app)
    }

    /// Both are there until the last moment, so that a problem leaves the old one as it was.
    pub fn replace(dmg: &Path, dir: &Path, app: &Path) -> Result<(), String> {
        let (volume, new, old) = (dir.join("volume"), app.with_extension("new"), dir.join("old.app"));
        fs::create_dir(&volume).map_err(text)?;
        run("hdiutil", &["attach".as_ref(), "-nobrowse".as_ref(), "-readonly".as_ref(), "-mountpoint".as_ref(), volume.as_ref(), dmg.as_ref()])?;
        let _ = fs::remove_dir_all(&new);
        let copied = run("ditto", &[volume.join("mDesk.app").as_ref(), new.as_ref()]);
        let _ = run("hdiutil", &["detach".as_ref(), "-force".as_ref(), volume.as_ref()]);
        let swapped = copied.and_then(|()| {
            fs::rename(app, &old).map_err(text)?;
            fs::rename(&new, app).map_err(|e| {
                let _ = fs::rename(&old, app);
                text(e)
            })
        });
        swapped.map_err(|e| {
            let _ = fs::remove_dir_all(&new);
            format!("mDesk can't be replaced where it is. Move it to your Applications folder, and try again. ({e})")
        })
    }
}

#[cfg(windows)]
mod system {
    use super::*;

    /// The installer shows how far it is, closes this mDesk, and starts the new one.
    pub fn install(setup: &Path, _: &Path) -> Result<(), String> {
        Command::new(setup).args(["/P", "/R", "/UPDATE"]).spawn().map(drop).map_err(text)
    }
}

#[cfg(target_os = "linux")]
mod system {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    pub fn install(file: &Path, _: &Path) -> Result<(), String> {
        let Some(app) = std::env::var_os("APPIMAGE").map(std::path::PathBuf::from) else {
            // Asks for the password in a window of the system.
            run("pkexec", &["dpkg".as_ref(), "-i".as_ref(), file.as_ref()])?;
            return start_later("env", &std::env::current_exe().map_err(text)?);
        };
        let new = app.with_extension("new");
        fs::copy(file, &new).map_err(text)?;
        fs::set_permissions(&new, fs::Permissions::from_mode(0o755)).map_err(text)?;
        fs::rename(&new, &app).map_err(text)?;
        start_later("env", &app)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_damaged_file_is_refused() {
        let file = std::env::temp_dir().join(format!("mdesk-update-{}", std::process::id()));
        fs::write(&file, "abc").unwrap();
        let sum = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let update = |sha256: &str| Update { version: "9.0.0".into(), url: String::new(), sha256: sha256.into() };
        assert_eq!(check(&file, &update(sum)), Ok(()));
        assert!(check(&file, &update(&sum.replace('b', "c"))).is_err());
        fs::remove_file(file).unwrap();
    }

    /// With a disk image made on the spot.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_new_app_takes_the_place_of_the_old_one() {
        let dir = std::env::temp_dir().join(format!("mdesk-swap-{}", std::process::id()));
        let (app, src, work) = (dir.join("Apps/mDesk.app"), dir.join("src"), dir.join("work"));
        for (place, what) in [(&app, "old"), (&src.join("mDesk.app"), "new")] {
            fs::create_dir_all(place).unwrap();
            fs::write(place.join("version"), what).unwrap();
        }
        fs::create_dir(&work).unwrap();
        let dmg = dir.join("mDesk.dmg");
        run("hdiutil", &["create".as_ref(), "-fs".as_ref(), "HFS+".as_ref(), "-srcfolder".as_ref(), src.as_ref(), dmg.as_ref()]).unwrap();
        system::replace(&dmg, &work, &app).unwrap();
        assert_eq!(fs::read_to_string(app.join("version")).unwrap(), "new");
        assert_eq!(fs::read_dir(dir.join("Apps")).unwrap().count(), 1, "nothing is left behind");

        // A file that is no disk image changes nothing.
        fs::remove_dir_all(&work).unwrap();
        fs::create_dir(&work).unwrap();
        fs::write(&dmg, "no").unwrap();
        assert!(system::replace(&dmg, &work, &app).is_err());
        assert_eq!(fs::read_to_string(app.join("version")).unwrap(), "new");
        fs::remove_dir_all(dir).unwrap();
    }
}
