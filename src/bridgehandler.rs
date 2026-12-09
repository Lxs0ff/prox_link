use std::fs;
use std::path::{Path, PathBuf};
use std::{io};
use steamlocate::SteamDir;

#[derive(Debug)]
pub enum BridgeError {
    InstallFailed,
    MissingAppRequirements,
    MissingApp,
}

// Allows `?` to automatically convert std::io::Error into BridgeError::InstallFailed
impl From<std::io::Error> for BridgeError {
    fn from(_: std::io::Error) -> Self {
        BridgeError::InstallFailed
    }
}

const ASSETTO_MANIFEST_INI: &[u8] = include_bytes!("lua/assetto/ProxLink/manifest.ini");
const ASSETTO_LUA_SCRIPT: &[u8] = include_bytes!("lua/assetto/ProxLink/ProxLink.lua");
const ASSETTO_ICON_PNG: &[u8] = include_bytes!("lua/assetto/ProxLink/icon.png");
const ASSETTO_APP_ID: u32 = 244210;

const BEAMNG_ZIP: &[u8] = include_bytes!("lua/beamng/ProxLink.zip");
const BEAMNG_APP_ID: u32 = 284160;

fn has_csp(ac_dir: &Path) -> bool {
    let dwrite_dll = ac_dir.join("dwrite.dll");
    let extension_lua = ac_dir.join("extension").join("lua");
    dwrite_dll.exists() && extension_lua.is_dir()
}

fn find_ac() -> Option<PathBuf> {
    let steam_dir = SteamDir::locate().ok()?;
    let (assetto, lib) = steam_dir.find_app(ASSETTO_APP_ID).ok()??;
    Some(lib.resolve_app_dir(&assetto))
}

fn change_config(name: &str) -> Result<(), BridgeError> {
    let user_profile = std::env::var("USERPROFILE").map_err(|_| BridgeError::InstallFailed)?;
    let cfg_path = PathBuf::from(user_profile)
        .join("Documents")
        .join("Assetto Corsa")
        .join("cfg")
        .join("python.ini");
    Ok(())
}

pub fn check_assetto_bridge() -> Result<(), BridgeError> {
    let ac_dir = find_ac().ok_or(BridgeError::MissingApp)?;

    if !has_csp(&ac_dir) {
        return Err(BridgeError::MissingAppRequirements);
    }

    let bridge_dir = ac_dir.join("apps").join("lua").join("ProxLink");
    fs::create_dir_all(&bridge_dir)?;
    fs::write(bridge_dir.join("manifest.ini"), ASSETTO_MANIFEST_INI)?;
    fs::write(bridge_dir.join("ProxLink.lua"), ASSETTO_LUA_SCRIPT)?;
    fs::write(bridge_dir.join("icon.png"), ASSETTO_ICON_PNG)?;

    println!("{}",ac_dir.into_string().expect("yup"));
    Ok(())
}

pub fn find_beamng() -> Option<PathBuf> {
    let steam_dir = SteamDir::locate().ok()?;
    let (beamng, lib) = steam_dir.find_app(BEAMNG_APP_ID).ok()??;
    Some(lib.resolve_app_dir(&beamng))
}

fn beamng_mods_dir() -> io::Result<PathBuf> {
    #[cfg(windows)]
    let user_folder = {
        let local_app_data = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .ok_or_else(|| io::Error::new(
                io::ErrorKind::NotFound,
                "LOCALAPPDATA is not set",
            ))?;

        local_app_data
            .join("BeamNG")
            .join("BeamNG.drive")
            .join("current")
    };

    #[cfg(target_os = "linux")]
    let user_folder = {
        let data_dir = dirs::data_local_dir()
            .ok_or_else(|| io::Error::new(
                io::ErrorKind::NotFound,
                "Could not determine the user's local data directory",
            ))?;

        data_dir
            .join("BeamNG")
            .join("BeamNG.drive")
            .join("current")
    };

    #[cfg(not(any(windows, target_os = "linux")))]
    compile_error!("This example supports Windows and Linux only.");

    Ok(user_folder.join("mods"))
}

pub fn check_beamng_bridge() -> Result<(), BridgeError> {
    let beamng_dir = find_beamng().ok_or(BridgeError::MissingApp)?;

    let bridge_dir = beamng_mods_dir()?;

    if fs::read(&bridge_dir.join("ProxLink.zip")).map(|b| b == BEAMNG_ZIP).unwrap_or(false) {
        return Ok(());
    }
    fs::write(bridge_dir.join("ProxLink.zip"), BEAMNG_ZIP)?;

    println!("{}",beamng_dir.into_string().expect("yup"));
    Ok(())
}