use networking::udp;
use slint::{ComponentHandle};

slint::include_modules!();

use std::sync::{Arc, RwLock};
use crate::telemetry::PlayerPosition;

#[derive(Default)]
pub struct AppState {
    pub latest_position: Option<PlayerPosition>,
    pub game: String,
    pub connected: bool,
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
    let ui_weak = ui.as_weak();
    let app_state: SharedAppState = Arc::new(RwLock::new(AppState::default()));

    /* 
    example of how to write to app state
    {
        let mut state = app_state.write().unwrap();
        state.game = "Assetto".to_string();
    }
    */

    ui.on_create_room_clicked(|game| {
        println!("Create room for: {game}");
    });

    ui.on_join_room_clicked(|game, code| {
        println!("Join {game} with code {code}");
    });

    ui.on_leave_room_clicked(|| {
        println!("Leave room");
    });

    ui.on_generate_new_invite(|| {
        println!("Generate a new invite");
    });

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let handle = runtime.handle().clone();

    handle.spawn(async {
        // Your async work here
    });

    let worker_state = Arc::clone(&app_state);
    let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();

    runtime.spawn_blocking(move || {
        telemetry::beamng::test_loop(worker_state,ui_weak,stop_rx);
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

    let _ = stop_tx.send(());
}
