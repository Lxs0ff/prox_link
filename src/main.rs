#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
use directories::ProjectDirs;
use networking::udp;
use slint::{ToSharedString, Weak};
use slint::{ComponentHandle,Model,VecModel};
use clipboard_win::{set_clipboard};
use tokio::time::Instant;
use tokio::sync::Notify;
use webrtc::data_channel::DataChannel;
use webrtc::peer_connection::PeerConnection;
slint::include_modules!();

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::rc::Rc;
use std::time::Duration;
use rand::random;
use crate::telemetry::PlayerPosition;
use crate::networking::signaling::{self, signal};

use serde::{Deserialize, Serialize};
use std::{fs, io, path::Path};

pub struct Player {
    pub username: String,
    pub listidx: usize,
    pub distance: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub roomhash: Option<[u8; 32]>,
}

enum InviteEnd {
    Taken(Result<String, signaling::RtcErrors>),
    Expired,
}

#[derive(Default)]
pub struct AppState {
    pub latest_position: Option<PlayerPosition>,
    pub plr_list: Vec<Player>,
    pub game: String,
    pub hosting: bool,
    pub token: Option<String>,
    pub room_code: Option<String>,
    pub invite_exp: Option<tokio::time::Instant>,
    pub ice_candidates: Option<Vec<String>>,    
    pub pcs: HashMap<String, Arc<dyn PeerConnection>>,
    pub dcs: HashMap<String, Arc<dyn DataChannel>>,
    pub vdcs: HashMap<String, Arc<dyn DataChannel>>,
    pub voice: Option<Arc<Mutex<audio::Voice>>>,
    pub username: String,
    pub temp_gathering_flag: Arc<Notify>,
    pub ui: Weak<AppWindow>,
    pub input_audio_device_ids: HashMap<String,cpal::DeviceId>,
    pub output_audio_device_ids: HashMap<String,cpal::DeviceId>,
    pub selected_in_id: Option<cpal::DeviceId>,
    pub selected_out_id: Option<cpal::DeviceId>,
    pub plr_muted: HashMap<String,bool>,
    pub plr_prox: HashMap<String,bool>,
    pub plr_seen: HashSet<String>,
    pub plr_gain: HashMap<String, f32>,
    pub max_dst: f32,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    selected_input: String,
    selected_output: String,
}

pub type SharedAppState = Arc<RwLock<AppState>>;

mod bridgehandler;
mod networking;
mod telemetry;
mod audio;

fn settings_path() -> io::Result<PathBuf> {
    let project_dirs = ProjectDirs::from("com", "Lxs", "ProxLink")
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "Could not determine the user config directory",
            )
        })?;

    Ok(project_dirs.config_dir().join("settings.toml"))
}

fn load_settings() -> Settings {
    fs::read_to_string(settings_path().unwrap())
        .ok()
        .and_then(|text| toml::from_str(&text).ok())
        .unwrap_or_default()
}

fn save_settings(settings: &Settings) -> io::Result<()> {
    let path = settings_path()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let text = toml::to_string_pretty(settings)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;

    fs::write(path, text)
}

//#[tokio::main]
fn main()  {
    slint::BackendSelector::new()
    .backend_name("winit".into())
    .renderer_name("software".into())
    .select()
    .expect("backend selection failed");

    rustls::crypto::ring::default_provider()
        .install_default()
        .expect("Failed to install Rustls crypto provider");

    let ui = AppWindow::new().expect("App window creation error!");
    //let ui_weak = ui.as_weak();

    let app_state: SharedAppState = Arc::new(RwLock::new(AppState::default()));
    
    let players = Rc::new(VecModel::<playerInfo>::default());
    ui.set_players(players.clone().into());

    let sett = load_settings();
    let saved_input = sett.selected_input;
    let saved_output = sett.selected_output;

    {
        let mut write = app_state.write().unwrap();
            write.ui = ui.as_weak();
            write.game = "Assetto Corsa".to_string();
            write.hosting = false;
            write.latest_position = None;
            write.room_code = None;
            write.token = None;
            write.invite_exp = None;
            write.ice_candidates = None;
            write.max_dst = 250.0;
    }

    let runtime = tokio::runtime::Runtime::new().unwrap();

    /* 
    example of how to write to app state
    {
        let mut state = app_state.write().unwrap();
        state.game = "Assetto".to_string();
    }
    */

    let stop_tx = Arc::new(std::sync::Mutex::new(None::<std::sync::mpsc::Sender<()>>));
    let stop_tx_for_create = Arc::clone(&stop_tx);
    let stop_tx_for_join = Arc::clone(&stop_tx);
    let stop_tx_for_leave = Arc::clone(&stop_tx);

    ui.on_set_muted_player({
        let state = Arc::clone(&app_state);
        move |name,muted| {
            state.write().unwrap().plr_muted.insert(name.to_string(), muted);
        }
    });

    ui.on_set_player_gain({
        let state = Arc::clone(&app_state);
        move |name, gain| {
            state.write().unwrap().plr_gain.insert(name.to_string(), gain);
        }
    });

    ui.on_set_max_dist({
        let state = Arc::clone(&app_state);
        move |value| {
            state.write().unwrap().max_dst = value;
            if let Some(voice) = state.read().unwrap().voice.clone() {
                voice.lock().unwrap().set_max_dst(value);
            }
        }
    });

    ui.on_reload_voice({
    let state = Arc::clone(&app_state);
    let handle = runtime.handle().clone();
    move || {
        let in_room = !state.read().unwrap().vdcs.is_empty();
        if !in_room { return; }

        audio::stop_voice(state.clone());

        let state = state.clone();
        handle.spawn_blocking(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            audio::start_voice(state);
        });
    }
});

    ui.on_chose_selected_input({
        let state = Arc::clone(&app_state);
        let ui_weak = ui.as_weak();

        move |name| {
            let selected_name = name.to_string();

            let selected_id = {
                let state = state.read().unwrap();
                state.input_audio_device_ids.get(&selected_name).cloned()
            };

            let Some(selected_id) = selected_id else {
                eprintln!("Selected input device is no longer available: {selected_name}");
                return;
            };

            state.write().unwrap().selected_in_id = Some(selected_id);
            let ui_weak = ui_weak.clone();

            if let Err(err) = slint::invoke_from_event_loop(move || {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_selected_input(selected_name.clone().into());
                    let settings = Settings {
                        selected_input: selected_name,
                        selected_output: ui.get_selected_output().to_string(),
                    };
                    if let Err(err) = save_settings(&settings) {
                        eprintln!("Could not save audio settings: {err}");
                    }
                }
            }) {
                eprintln!("Could not schedule input selection update: {err}");
            }
        }
    });

    ui.on_chose_selected_output({
        let state = Arc::clone(&app_state);
        let ui_weak = ui.as_weak();

        move |name| {
            let selected_name = name.to_string();

            let selected_id = {
                let state = state.read().unwrap();
                state.output_audio_device_ids.get(&selected_name).cloned()
            };

            let Some(selected_id) = selected_id else {
                eprintln!("Selected output device is no longer available: {selected_name}");
                return;
            };

            state.write().unwrap().selected_out_id = Some(selected_id);
            let ui_weak = ui_weak.clone();

            if let Err(err) = slint::invoke_from_event_loop(move || {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_selected_output(selected_name.clone().into());
                    let settings = Settings {
                        selected_input: ui.get_selected_input().to_string(),
                        selected_output: selected_name,
                    };
                    if let Err(err) = save_settings(&settings) {
                        eprintln!("Could not save audio settings: {err}");
                    }
                }
            }) {
                eprintln!("Could not schedule output selection update: {err}");
            }
        }
    });

    ui.on_update_audio_devices({
        let state = Arc::clone(&app_state);
        let ui_weak = ui.as_weak();
        let saved_input = saved_input.clone();
        let saved_output = saved_output.clone();

        move || {
            let devices = match audio::audio_device_choices() {
                Ok(devices) => devices,
                Err(err) => {
                    eprintln!("Could not enumerate audio devices: {err}");
                    return;
                }
            };

            let mut in_display_names = Vec::new();
            let mut out_display_names = Vec::new();
            let mut input_ids_by_name = HashMap::new();
            let mut output_ids_by_name = HashMap::new();
            let mut counts = HashMap::<String, usize>::new();

            for (name, id, inout) in devices {
                let count = counts.entry(name.clone()).or_insert(0);
                *count += 1;

                let display_name = if *count == 1 {
                    name
                } else {
                    format!("{name} ({count})")
                };

                if inout.0 {
                    in_display_names.push(display_name.clone());
                    input_ids_by_name.insert(display_name.clone(), id.clone());
                }

                if inout.1 {
                    out_display_names.push(display_name.clone());
                    output_ids_by_name.insert(display_name.clone(), id);
                }
            }

            match state.write() {
                Ok(mut state) => {
                    state.input_audio_device_ids = input_ids_by_name;
                    state.output_audio_device_ids = output_ids_by_name;
                }
                Err(err) => {
                    eprintln!("Audio state lock failed: {err}");
                    return;
                }
            }

            let selected_input = if in_display_names.iter().any(|name| name == &saved_input) {
                saved_input.clone()
            } else {
                in_display_names.first().cloned().unwrap_or_default()
            };

            let selected_output =
                if out_display_names.iter().any(|name| name == &saved_output) {
                    saved_output.clone()
                } else {
                    out_display_names.first().cloned().unwrap_or_default()
                };

            let weak = ui_weak.clone();

            if let Err(err) = slint::invoke_from_event_loop(move || {
                if let Some(ui) = weak.upgrade() {
                    let in_names: Vec<slint::SharedString> =
                        in_display_names.into_iter().map(Into::into).collect();
                    let out_names: Vec<slint::SharedString> =
                        out_display_names.into_iter().map(Into::into).collect();

                    ui.set_input_audio_devices(
                        slint::ModelRc::new(slint::VecModel::from(in_names)),
                    );
                    ui.set_output_audio_devices(
                        slint::ModelRc::new(slint::VecModel::from(out_names)),
                    );

                    if !selected_input.is_empty() {
                        ui.set_selected_input(selected_input.clone().into());
                        ui.invoke_chose_selected_input(selected_input.into());
                    }

                    if !selected_output.is_empty() {
                        ui.set_selected_output(selected_output.clone().into());
                        ui.invoke_chose_selected_output(selected_output.into());
                    }
                }
            }) {
                eprintln!("Could not schedule audio-device UI update: {err}");
            }
        }
    });

    ui.on_create_room_clicked({
        let handle = runtime.handle().clone();
        let state = Arc::clone(&app_state);
        let ui_weak = ui.as_weak();

        move |game| {
            let rqstate = Arc::clone(&state);
            let ui_weaker = ui_weak.clone();
            handle.spawn(async move {
                match reqwest::get("https://0x1.lxsdev.net/create").await {
                    Ok(response) => match response.text().await {
                        Ok(body) => match serde_json::from_str::<serde_json::Value>(&body) {
                            Ok(json) => {
                                let room_code = json["RoomID"].as_str().unwrap_or_default().to_owned();
                                let room_code_copy = room_code.clone();
                                let room_code_copy_race = room_code.clone();
                                let token = json["OwnerToken"].as_str().unwrap_or_default().to_owned();
                                let token_copy = token.clone();
                                let ui_weak_exp = ui_weaker.clone();
                                println!("Room Code -> {}",room_code);
                                println!("Owner Token -> {}",token);
                                rqstate.write().unwrap().room_code = Some(room_code);
                                rqstate.write().unwrap().token = Some(token);
                                rqstate.write().unwrap().invite_exp = Some(Instant::now() + Duration::from_mins(9));
                                rqstate.write().unwrap().plr_list.clear();
                                rqstate.write().unwrap().hosting = true;

                                let _ = slint::invoke_from_event_loop(move || {
                                    if let Some(ui) = ui_weaker.upgrade() {
                                        ui.set_room_code(room_code_copy.to_shared_string());
                                        ui.set_invite_exp_txt("9min 0s".to_shared_string());
                                    }
                                });
                                
                                let istate = Arc::clone(&rqstate);
                                
                                let end = tokio::select! {
                                    result = signal(room_code_copy_race,Some(token_copy),Arc::clone(&istate),) => InviteEnd::Taken(result),
                                    _ = tokio::time::sleep(Duration::from_mins(9)) => InviteEnd::Expired,
                                };

                                match end {
                                    InviteEnd::Taken(Ok(username)) => {
                                        {
                                            let mut state = istate.write().unwrap();
                                            state.invite_exp = None;
                                            state.room_code = None;
                                            state.token = None;
                                            let ui_username = username.clone();
                                            let ui_weak = ui_weak_exp.clone();
                                            
                                            if !state.plr_seen.contains(&username) {
                                                state.plr_seen.insert(username.clone());
                                                let _ = slint::invoke_from_event_loop(move || {
                                                    if let Some(ui) = ui_weak.upgrade() {
                                                        let players = ui.get_players();
                                                        let _ = players.push_row(playerInfo {
                                                            name: ui_username.into(),
                                                            is_speaking: false,
                                                            distance_meters: 0,
                                                        });
                                                    }
                                                });

                                                let idx = state.plr_list.len();
                                                state.plr_list.push(
                                                    Player { 
                                                        username:username,
                                                        listidx: idx,
                                                        distance: 0.0,
                                                        yaw:0.0,
                                                        pitch:0.0,
                                                        roomhash: None
                                                    }
                                                );
                                            }
                                        }

                                        let _ = slint::invoke_from_event_loop(move || {
                                            if let Some(ui) = ui_weak_exp.upgrade() {
                                                ui.set_room_code("EXPIRED".into());
                                                ui.set_invite_exp_txt("EXPIRED".into());
                                                ui.set_show_new_invite(true);
                                            }
                                        });
                                        println!("Room code was taken!");
                                    }
                                    InviteEnd::Taken(Err(error)) => {
                                        istate.write().unwrap().invite_exp = None;
                                        istate.write().unwrap().room_code = None;
                                        istate.write().unwrap().token = None;
                                        let _ = slint::invoke_from_event_loop(move || {
                                            if let Some(ui) = ui_weak_exp.upgrade() {
                                                ui.set_room_code("EXPIRED".into());
                                                ui.set_invite_exp_txt("EXPIRED".into());
                                                ui.set_show_new_invite(true);
                                            }
                                        });
                                        println!("Room code expired...");
                                    }
                                    InviteEnd::Expired => {
                                        istate.write().unwrap().invite_exp = None;
                                        istate.write().unwrap().room_code = None;
                                        istate.write().unwrap().token = None;
                                        let _ = slint::invoke_from_event_loop(move || {
                                            if let Some(ui) = ui_weak_exp.upgrade() {
                                                ui.set_room_code("EXPIRED".into());
                                                ui.set_invite_exp_txt("EXPIRED".into());
                                                ui.set_show_new_invite(true);
                                            }
                                        });
                                        println!("Room code expired...");
                                    }
                                }
                            },
                            Err(error) => eprintln!("Failed to parse JSON: {error}"),
                        },
                        Err(error) => eprintln!("Failed to read response body: {error}"),
                    },
                    Err(error) => eprintln!("Request failed: {error}"),
                }
                // TODO: IMPLEMENT WS CONNECTION
            });
        
            if let Some(tx) = stop_tx_for_create.lock().unwrap().take() {
                let _ = tx.send(());
            }

            let (tx, rx) = std::sync::mpsc::channel::<()>();
            *stop_tx_for_create.lock().unwrap() = Some(tx);

            let state = Arc::clone(&state);
            let ui_weak = ui_weak.clone();

            handle.spawn_blocking(move || {
                let game = state.read().unwrap().game.clone();
                match game.as_str() {
                    "Assetto Corsa" => telemetry::assetto::update_loop(state, ui_weak, rx),
                    "BeamNG" => telemetry::beamng::update_loop(state, ui_weak, rx),
                    _ => eprintln!("Error starting game bridge"),
                }
            });
        }
    });

    ui.on_generate_new_invite({
        let handle = runtime.handle().clone();
        let state = Arc::clone(&app_state);
        let ui_weak = ui.as_weak();
        move || {
            let rqstate = Arc::clone(&state);
            let ui_weaker = ui_weak.clone();

            handle.spawn(async move {
                match reqwest::get("https://0x1.lxsdev.net/create").await {
                    Ok(response) => match response.text().await {
                        Ok(body) => match serde_json::from_str::<serde_json::Value>(&body) {
                            Ok(json) => {
                                let room_code = json["RoomID"].as_str().unwrap_or_default().to_owned();
                                let room_code_copy = room_code.clone();
                                let room_code_copy_race = room_code.clone();
                                let token = json["OwnerToken"].as_str().unwrap_or_default().to_owned();
                                let token_copy = json["OwnerToken"].as_str().unwrap_or_default().to_owned();
                                let ui_weak_exp = ui_weaker.clone();
                                println!("Room Code -> {}",room_code);
                                println!("Owner Token -> {}",token);
                                rqstate.write().unwrap().room_code = Some(room_code);
                                rqstate.write().unwrap().token = Some(token);
                                rqstate.write().unwrap().invite_exp = Some(Instant::now() + Duration::from_mins(9));
                                let _ = slint::invoke_from_event_loop(move || {
                                    if let Some(ui) = ui_weaker.upgrade() {
                                        ui.set_room_code(room_code_copy.to_shared_string());
                                        ui.set_invite_exp_txt("9min 0s".to_shared_string());
                                    }
                                });
                                let istate = Arc::clone(&rqstate);
                                
                                let end = tokio::select! {
                                    result = signal(room_code_copy_race,Some(token_copy),Arc::clone(&istate),) => InviteEnd::Taken(result),
                                    _ = tokio::time::sleep(Duration::from_mins(9)) => InviteEnd::Expired,
                                };

                                match end {
                                    InviteEnd::Taken(Ok(username)) => {

                                        {
                                            let mut state = istate.write().unwrap();
                                            state.invite_exp = None;
                                            state.room_code = None;
                                            state.token = None;

                                            let ui_username = username.clone();
                                            let ui_weak = ui_weak_exp.clone();
                                            
                                            if !state.plr_seen.contains(&username) {
                                                state.plr_seen.insert(username.clone());
                                                let _ = slint::invoke_from_event_loop(move || {
                                                    if let Some(ui) = ui_weak.upgrade() {
                                                        let players = ui.get_players();
                                                        let _ = players.push_row(playerInfo {
                                                            name: ui_username.into(),
                                                            is_speaking: false,
                                                            distance_meters: 0,
                                                        });
                                                    }
                                                });

                                                let idx = state.plr_list.len();
                                                state.plr_list.push(
                                                    Player { 
                                                        username:username,
                                                        listidx: idx,
                                                        distance: 0.0,
                                                        yaw:0.0,
                                                        pitch:0.0,
                                                        roomhash: None
                                                    }
                                                );
                                            }
                                        }

                                        let _ = slint::invoke_from_event_loop(move || {
                                            if let Some(ui) = ui_weak_exp.upgrade() {
                                                ui.set_room_code("EXPIRED".into());
                                                ui.set_invite_exp_txt("EXPIRED".into());
                                                ui.set_show_new_invite(true);
                                            }
                                        });
                                        println!("Room code was taken!");
                                    }
                                    InviteEnd::Taken(Err(error)) => {
                                        istate.write().unwrap().invite_exp = None;
                                        istate.write().unwrap().room_code = None;
                                        istate.write().unwrap().token = None;
                                        let _ = slint::invoke_from_event_loop(move || {
                                            if let Some(ui) = ui_weak_exp.upgrade() {
                                                ui.set_room_code("EXPIRED".into());
                                                ui.set_invite_exp_txt("EXPIRED".into());
                                                ui.set_show_new_invite(true);
                                            }
                                        });
                                        println!("Room code expired...");
                                    }
                                    InviteEnd::Expired => {
                                        istate.write().unwrap().invite_exp = None;
                                        istate.write().unwrap().room_code = None;
                                        istate.write().unwrap().token = None;
                                        let _ = slint::invoke_from_event_loop(move || {
                                            if let Some(ui) = ui_weak_exp.upgrade() {
                                                ui.set_room_code("EXPIRED".into());
                                                ui.set_invite_exp_txt("EXPIRED".into());
                                                ui.set_show_new_invite(true);
                                            }
                                        });
                                        println!("Room code expired...");
                                    }
                                }
                            },
                            Err(error) => eprintln!("Failed to parse JSON: {error}"),
                        },
                        Err(error) => eprintln!("Failed to read response body: {error}"),
                    },
                    Err(error) => eprintln!("Request failed: {error}"),
                }
                // TODO: IMPLEMENT WS CONNECTION
            });
        }
    });

    ui.on_change_selected_game({
        let ui_state = Arc::clone(&app_state);
        move |game| {
            let mut state = ui_state.write().unwrap();
            state.game = game.to_string().clone();
        }
    });

    ui.on_change_username({
        let ui_state = Arc::clone(&app_state);
        move |username| {
            let mut state = ui_state.write().unwrap();
            state.username = username.to_string().clone();
        }
    });

    ui.on_add_test_player({
            let handle = runtime.handle().clone();
            let state = Arc::clone(&app_state);
            let players = players.clone();
            move || {
                let new_username = format!("Test-Player#{}", players.row_count());
                let state_for_task = Arc::clone(&state);
                let username_for_task = new_username.clone();

                handle.spawn(async move {
                    let dcs = {
                        let state = state_for_task.read().unwrap();
                        state
                            .plr_list
                            .iter()
                            .filter_map(|p| state.dcs.get(&p.username).cloned())
                            .collect::<Vec<_>>()
                    };

                    let message = format!("/newplr {}", username_for_task);
                    for dc in dcs {
                        let _ = dc.send_text(&message).await;
                    }
                });
                {
                    let mut state = state.write().unwrap();
                    let idx = state.plr_list.len();
                    state.plr_list.push(
                        Player { 
                            username: new_username.to_string().into(),
                            listidx: idx,
                            distance: 0.0,
                            yaw:0.0,
                            pitch:0.0,
                            roomhash: None
                        }
                    );
                }
                players.push(playerInfo {
                        name: new_username.into(),
                        is_speaking: random::<bool>(),
                        distance_meters: 0,
                    }
                );
            }
        }
    );

    ui.on_join_room_clicked({
        let handle = runtime.handle().clone();
        let state = Arc::clone(&app_state);
        let ui_weak = ui.as_weak();

        move |game, code| {
            
            println!("Trying to join {game} room with code -> {code}");

            if let Some(tx) = stop_tx_for_join.lock().unwrap().take() {
                let _ = tx.send(());
            }

            let (tx, rx) = std::sync::mpsc::channel::<()>();
            *stop_tx_for_join.lock().unwrap() = Some(tx);

            let state = Arc::clone(&state);
            /*
            {
                let mut state = state.write().unwrap();
                state.latest_position = Some(PlayerPosition {
                    x: 600.0,
                    y: 100.0,
                    z: 500.0,
                    yaw: 2.0,
                    pitch: 0.0,
                    room_hash: [
                        0x7a, 0x1f, 0xc4, 0x92, 0x3b, 0xe8, 0x05, 0xd1,
                        0x66, 0xa0, 0x2d, 0xf7, 0x81, 0x4c, 0xb3, 0x59,
                        0xde, 0x37, 0x90, 0x0b, 0xa5, 0x62, 0x1e, 0xc8,
                        0x43, 0xfa, 0x74, 0x16, 0x8d, 0x20, 0xbb, 0x61,
                    ],
                    room_string: String::new(),
                    username:state.username.clone()
                })
            }
            */
            let ui_weak = ui_weak.clone();
            let game_name = game.to_string();

            let code_copy = code.clone();
            
            let istate = Arc::clone(&state);
            
            handle.spawn(async move {
                let ui_weaker = ui_weak.clone();
                match signal(code_copy.to_string(),None, Arc::clone(&istate)).await {
                    Ok(username) => {
                        println!("Signaling successful");
                        let state = Arc::clone(&state);
                        {
                            let mut state = state.write().unwrap();
                            state.plr_list.clear();

                            /*
                            let ui_username = username.clone();
                            let ui_weak = ui_weak.clone();
                            
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = ui_weak.upgrade() {
                                    let players = ui.get_players();
                                    let _ = players.push_row(playerInfo {
                                        name: ui_username.into(),
                                        is_speaking: false,
                                        distance_meters: 0,
                                    });
                                }
                            });

                            let idx = state.plr_list.len();
                            state.plr_list.push(
                                Player { 
                                    username:username,
                                    listidx: idx
                                }
                            );
                            */
                        }

                        let ui_weak = ui_weak.clone();

                        tokio::task::spawn_blocking(move || {
                            match game_name.as_str() {
                                "Assetto Corsa" => telemetry::assetto::update_loop(state, ui_weak, rx),
                                "BeamNG" => telemetry::beamng::update_loop(state, ui_weak, rx),
                                _ => eprintln!("Error starting game bridge"),
                            }
                        });
                        
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_weaker.upgrade() {
                                ui.set_conn_page_vis(true);
                                ui.set_main_page_vis(false);
                                ui.set_load_page_vis(false);
                                ui.set_last_page("c".to_shared_string());
                            }
                        });
                    }
                    Err(err) => {
                        eprintln!("An error happened while signaling...");
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_weak.upgrade() {
                                ui.invoke_leave_room_clicked();
                                ui.set_load_page_vis(false);
                            }
                        });
                    }
                }
            });
        }
    });

    ui.on_leave_room_clicked({
        let handle = runtime.handle().clone();
        let players = players.clone();
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&app_state);

        move || {
            let state_handle = state.clone();
            let ui_weaker = ui_weak.clone();
            if let Some(tx) = stop_tx_for_leave.lock().unwrap().take() {
                let _ = tx.send(());
            }

            players.clear();

            let (pcs, dcs, vdcs, me) = {
                let mut state: std::sync::RwLockWriteGuard<'_, AppState> = state.write().unwrap();
                //if let Some(t) = state.invite_task.take() { t.abort(); }
                state.plr_list.clear();
                state.invite_exp = None;
                state.room_code = None;
                state.token = None;
                state.hosting = false;
                state.plr_muted.clear();
                state.plr_prox.clear();
                state.plr_seen.clear();
                state.plr_gain.clear();
                (std::mem::take(&mut state.pcs), std::mem::take(&mut state.dcs), std::mem::take(&mut state.vdcs), state.username.clone())
            };

            audio::stop_voice(state_handle.clone());
            
            handle.spawn(async move {
                let msg = format!("/leaving {me}");
                for dc in dcs.values() { let _ = dc.send_text(&msg).await; }
                tokio::time::sleep(Duration::from_millis(250)).await;
                for dc in dcs.values() { let _ = dc.close().await; }
                for pc in pcs.values() { let _ = pc.close().await; }
                for dc in vdcs.values() { let _ = dc.close().await; }
            });

            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = ui_weaker.upgrade() {
                    ui.set_invite_exp_txt("".to_shared_string());
                    ui.set_room_code("".to_shared_string());
                    ui.set_conn_page_vis(false);
                    ui.set_main_page_vis(true);
                    ui.set_last_page("m".to_shared_string());
                    ui.set_show_new_invite(false);
                }
            });

            println!("Left room ...")
        }
    });

    ui.on_copy_room_code({
        let state = Arc::clone(&app_state);
        move || {
            let code = state
                .read()
                .unwrap()
                .room_code
                .clone()
                .unwrap_or("".to_string());

            if let Err(error) = set_clipboard(clipboard_win::formats::Unicode, code.as_str()) {
                eprintln!("Could not copy room code: {error}");
            }
        }
    });

    let ui_weak_timer = ui.as_weak();

    let state_ui = Arc::clone(&app_state);

    let ui_timer = slint::Timer::default();
    ui_timer.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_millis(50),
        move || {
            if let Some(ui) = ui_weak_timer.upgrade() {
                let has_pos = state_ui.read().unwrap().latest_position.is_some();   
                if has_pos {

                    let dists: Vec<(String, i32)> = {
                        let s = state_ui.read().unwrap();
                        s.plr_list.iter().map(|p| (p.username.clone(), p.distance as i32)).collect()
                    };                                                                

                    for i in 0..players.row_count() {
                        if let Some(mut player) = players.row_data(i) {
                            if let Some((_, d)) = dists.iter().find(|(n, _)| n.as_str() == player.name.as_str()) {
                                player.distance_meters = *d;
                                players.set_row_data(i, player);
                            }
                        }
                    }
                }
                let exp = state_ui.read().unwrap().invite_exp;
                if let Some(exp) = exp {
                    let secs = exp.saturating_duration_since(Instant::now()).as_secs();
                    ui.set_invite_exp_txt(
                        format!(
                            "{}min {}s",
                            secs/60,secs%60
                        ).into()
                    );
                } else {
                    ui.set_invite_exp_txt("".to_shared_string());
                }
            }
        },
    );
    
    ui.invoke_update_audio_devices();
    ui.run().expect("Slint event loop error");
    ui.invoke_leave_room_clicked();

    if let Some(tx) = stop_tx.lock().unwrap().take() {
        let _ = tx.send(());
    }
}
