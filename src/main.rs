use networking::udp;
use networking::rtc;
use slint::{ComponentHandle,Model,VecModel};
use slint::Weak;
use tokio::time::Instant;

slint::include_modules!();

use std::sync::mpsc::Receiver;
use std::sync::{Arc, RwLock};
use std::rc::Rc;
use std::time::Duration;
use rand::random;
use crate::telemetry::PlayerPosition;

#[derive(Default)]
pub struct AppState {
    pub latest_position: Option<PlayerPosition>,
    pub game: String,
    pub connected: bool,
    pub token: Option<String>,
    pub room_code: Option<String>,
    pub invite_exp: Option<tokio::time::Instant>
}

pub type SharedAppState = Arc<RwLock<AppState>>;

mod bridgehandler;
mod networking;
mod telemetry;
mod audio;

//#[tokio::main]
fn main()  {
    slint::BackendSelector::new()
    .backend_name("winit".into())
    .renderer_name("software".into())
    .select()
    .expect("backend selection failed");

    let ui = AppWindow::new().expect("App window creation error!");
    //let ui_weak = ui.as_weak();

    let app_state: SharedAppState = Arc::new(RwLock::new(AppState::default()));

    {
        let mut write = app_state.write().unwrap();
            write.game = "Assetto Corsa".to_string();
            write.connected = false;
            write.latest_position = None;
            write.room_code = None;
            write.token = None;
            write.invite_exp = None;
    }

    let runtime = tokio::runtime::Runtime::new().unwrap();
    
    
    /* 

    let handle = runtime.handle().clone();
    handle.spawn(async {
        let _ = rtc::signal("savvy-dome-209".to_string()).await;
    });

    */

    //let worker_state = Arc::clone(&app_state);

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

    ui.on_create_room_clicked({
        let handle = runtime.handle().clone();
        let state = Arc::clone(&app_state);
        let ui_weak = ui.as_weak();

        move |game| {
            let rqstate = Arc::clone(&state);;
            handle.spawn(async move {
                match reqwest::get("https://0x1.lxsdev.net/create").await {
                    Ok(response) => match response.text().await {
                        Ok(body) => match serde_json::from_str::<serde_json::Value>(&body) {
                            Ok(json) => {
                                let room_code = json["RoomID"].as_str().unwrap_or_default().to_owned();
                                let token = json["OwnerToken"].as_str().unwrap_or_default().to_owned();
                                println!("Room Code -> {}",room_code);
                                println!("Owner Token -> {}",token);
                                rqstate.write().unwrap().room_code = Some(room_code);
                                rqstate.write().unwrap().token = Some(token);
                                rqstate.write().unwrap().invite_exp = Some(Instant::now() + Duration::from_mins(9));
                                let istate = Arc::clone(&rqstate);
                                tokio::spawn(async move {
                                    tokio::time::sleep(Duration::from_mins(9)).await;
                                    istate.write().unwrap().invite_exp = None;
                                    istate.write().unwrap().room_code = None;
                                    istate.write().unwrap().token = None;
                                });
                            },
                            Err(error) => eprintln!("Failed to parse JSON: {error}"),
                        },
                        Err(error) => eprintln!("Failed to read response body: {error}"),
                    },
                    Err(error) => eprintln!("Request failed: {error}"),
                }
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

    ui.on_change_selected_game({
        let ui_state = Arc::clone(&app_state);
        move |game| {
            let mut state = ui_state.write().unwrap();
            state.game = game.to_string().clone();
        }
    });

    let players = Rc::new(VecModel::<playerInfo>::default());
    ui.set_players(players.clone().into());

    ui.on_add_test_player({
            let players = players.clone();
            move || {
                players.push(playerInfo {
                        name: format!("Test-Player#{}",players.row_count()).into(),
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
            if let Some(tx) = stop_tx_for_join.lock().unwrap().take() {
                let _ = tx.send(());
            }

            let (tx, rx) = std::sync::mpsc::channel::<()>();
            *stop_tx_for_join.lock().unwrap() = Some(tx);

            let state = Arc::clone(&state);
            let ui_weak = ui_weak.clone();
            let game_name = game.to_string();

            handle.spawn_blocking(move || {
                    match game_name.as_str() {
                        "Assetto Corsa" => telemetry::assetto::update_loop(state, ui_weak, rx),
                        "BeamNG" => telemetry::beamng::update_loop(state, ui_weak, rx),
                        _ => eprintln!("Error starting game bridge"),
                    }
                }
            );
            println!("Joined {game} with room code -> {code}");
        }
    });

    ui.on_leave_room_clicked({
        let players = players.clone();
        move || {
            if let Some(tx) = stop_tx_for_leave.lock().unwrap().take() {
                let _ = tx.send(());
            }
            players.clear();
            println!("Left room ...")
        }
    });

    ui.on_generate_new_invite(|| {
        println!("Generate a new invite");
    });

    let ui_weak_timer = ui.as_weak();

    let state_ui = Arc::clone(&app_state);

    let ui_timer = slint::Timer::default();
    ui_timer.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_millis(50),
        move || {
            if let (Some(ui), Some(p)) = (
                ui_weak_timer.upgrade(),
                state_ui.read().unwrap().latest_position.clone(),
            ) {
                let dst = (p.x.powi(2) + p.y.powi(2) + p.z.powi(2)).sqrt() as i32;
                let players = players.clone();
                for i in 0..players.row_count() {
                    if let Some(mut player) = players.row_data(i) {
                        player.distance_meters = dst;
                        players.set_row_data(i, player);
                    }
                }
                ui.set_position_text(
                    format!(
                        "X: {:.2}\nY: {:.2}\nZ: {:.2}\nYaw: {:.2}\nPitch: {:.2}\nRoom: {}",
                        p.x, p.y, p.z, p.yaw, p.pitch, p.room_string
                    )
                    .into(),
                );
            }
        },
    );
    
    ui.run().expect("Slint event loop error");

    if let Some(tx) = stop_tx.lock().unwrap().take() {
        let _ = tx.send(());
    }
}
