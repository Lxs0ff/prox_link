use std::fs;
use std::path::{Path, PathBuf};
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

const MANIFEST_INI: &[u8] = include_bytes!("lua/assetto/ProxLink/manifest.ini");
const LUA_SCRIPT: &[u8] = include_bytes!("lua/assetto/ProxLink/ProxLink.lua");
const ICON_PNG: &[u8] = include_bytes!("lua/assetto/ProxLink/icon.png");
const ASSETTO_APP_ID: u32 = 244210;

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
    fs::write(bridge_dir.join("manifest.ini"), MANIFEST_INI)?;
    fs::write(bridge_dir.join("ProxLink.lua"), LUA_SCRIPT)?;
    fs::write(bridge_dir.join("icon.png"), ICON_PNG)?;

    println!("{}",ac_dir.into_string().expect("yup"));
    Ok(())
}