pub mod assetto;
pub mod beamng;

#[derive(Debug, Clone, PartialEq)]
pub struct PlayerPosition {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub room_hash: [u8; 32],
    pub room_string: String
}

pub trait Telemetry: Send + Sync{
    fn outputPos(&self) -> Option<PlayerPosition>;
}
