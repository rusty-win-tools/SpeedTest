use anyhow::{Context, Result, ensure};
use rusty_speedtest_peer::{Device, Host, Link, adapters};
use std::{env, thread, time::Duration};

fn main() -> Result<()> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    if args.is_empty() || args == ["--help"] {
        println!("rusty-speedtest-peer --share <private IPv4> <name>");
        println!("Advertise and respond to Rusty speed tests on this trusted LAN for 30 minutes.");
        println!("Up to 48 MiB each way per test. No file access. Ctrl+C stops sharing.");
        for adapter in adapters()? {
            println!("  {}  {}", adapter.ip, adapter.name);
        }
        return Ok(());
    }
    ensure!(
        args.len() == 3 && args[0] == "--share",
        "Run with --help for usage."
    );
    let ip = args[1].parse().context("Expected a local IPv4 address.")?;
    let host = Host::start(
        ip,
        Device {
            name: args[2].clone(),
            link: Link::Companion,
        },
    )?;
    println!(
        "Advertising {} on {ip} for 30 minutes. Ctrl+C to stop.",
        args[2]
    );
    let mut previous = String::new();
    loop {
        let (state, _) = host.poll();
        if previous != state.message {
            println!("{}", state.message);
            previous = state.message;
        }
        if state.closed {
            break;
        }
        thread::sleep(Duration::from_millis(500));
    }
    Ok(())
}
