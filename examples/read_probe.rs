//! Development check: discover the probe, or use the given port, and print readings.
//!
//! `cargo run --example read_probe -- [PORT] [COUNT]`

use std::time::{Duration, Instant};

use water_activity::device::{self, Discovery};

fn main() {
    let mut args = std::env::args().skip(1);
    let ports = device::list_ports().unwrap_or_else(|e| panic!("cannot list ports: {e}"));
    for port in &ports {
        println!("port {} {:?}", port.name, port.usb);
    }
    let path = match args.next() {
        Some(path) => path,
        None => match device::discover(&ports) {
            Discovery::Found(port) => port.name,
            other => panic!("no single probe port: {other:?}"),
        },
    };
    let count: u32 = args.next().map_or(1, |n| n.parse().expect("COUNT"));
    let mut connection = device::open(&path).unwrap_or_else(|e| panic!("{e}"));
    println!("opened {path}");
    for _ in 0..count {
        let start = Instant::now();
        match connection.read_sample() {
            Ok(r) => println!(
                "{} °C  {} Aw  (raw {:?} {:?}, serial {:?}, {:?})",
                r.temperature_c,
                r.aw,
                r.humidity_raw.value,
                r.humidity_raw.unit,
                r.probe_serial,
                start.elapsed()
            ),
            Err(e) => println!("error: {e} ({:?})", start.elapsed()),
        }
        std::thread::sleep(Duration::from_secs(1).saturating_sub(start.elapsed()));
    }
}
