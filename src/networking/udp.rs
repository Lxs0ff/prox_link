use std::net::UdpSocket;
use bytemuck::pod_read_unaligned;
use sha2::{Digest, Sha256};
use crate::telemetry::{self, PlayerPosition};

pub struct UdpBridge {
    pub username: String,
    socket: std::net::UdpSocket,
    pub last_pos: Option<PlayerPosition>,
    pub last_updated: std::time::Instant
}

impl UdpBridge {
    pub fn new(port: u16,username: String) -> Result<Self, std::io::Error> {
        let socket = std::net::UdpSocket::bind(("127.0.0.1",port))?;
        socket.set_nonblocking(true)?;
        Ok(Self {socket, last_pos: None, last_updated: std::time::Instant::now(),username})
    }

    pub fn read(&mut self) -> Option<telemetry::PlayerPosition> {
        let mut rlen: Option<usize> = None;
        let mut buf = [0u8; 512];
        while let Ok((len, _)) = self.socket.recv_from(&mut buf) { 
            //println!("Received {} bytes", len);
            rlen = Some(len); 
        }
        if let Some(len) = rlen {
            let room_id = &buf[0..128].split(|&b| b == 0).next().unwrap_or(&[]);
            let room_string = String::from_utf8_lossy(room_id).into_owned();
            let room_hash = Sha256::digest(&room_string).into();
            let floats: [f32; 5] = pod_read_unaligned(&buf[128..148]);
            let pos = PlayerPosition {
                x: floats[0],
                y: floats[1],
                z: floats[2],
                yaw: floats[3],
                pitch: floats[4],
                room_hash,
                room_string,
                username:self.username.clone(),
            };
            self.last_pos = Some(pos.clone());
            self.last_updated = std::time::Instant::now();
            return Some(pos)
        }
        return None
    }

}