//! SigmaOS-camera-application — V4L2 camera control CLI.
//!
//! Commands:
//!   list                          enumerate /dev/video* devices
//!   info [dev]                    QUERYCAP (card/driver/caps)
//!   controls [dev]                list all V4L2 controls + values
//!   get <dev> <ctrl>              get one control (name or 0x…)
//!   set <dev> <ctrl> <value>      set a control
//!   formats [dev]                 list capture pixel formats
//!   caps [dev]                    human-readable capability list
//!
//! `dev` defaults to the first /dev/video* node.

use std::path::PathBuf;
use std::process::ExitCode;

use camera_application::{
    capability_names, get_control, list_controls, list_devices, list_formats, querycap,
    resolve_control_id, set_control,
};

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("sigmaos-camera: {msg}");
    ExitCode::from(1)
}

fn usage() -> ExitCode {
    eprintln!("usage: sigmaos-camera <list|info|controls|get|set|formats|caps> [dev] [args...]");
    ExitCode::from(2)
}

fn pick_dev(arg: Option<&String>) -> Result<PathBuf, String> {
    if let Some(p) = arg {
        let p = PathBuf::from(p);
        if !p.exists() {
            return Err(format!("device not found: {}", p.display()));
        }
        return Ok(p);
    }
    let devs = list_devices().map_err(|e| e.to_string())?;
    devs.into_iter()
        .next()
        .ok_or_else(|| "no /dev/video* devices".to_string())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first() else {
        return usage();
    };
    match cmd.as_str() {
        "list" => match list_devices() {
            Ok(devs) => {
                for d in devs {
                    match querycap(&d) {
                        Ok(i) => println!(
                            "{}: {} ({}) caps={}",
                            d.display(),
                            i.card,
                            i.driver,
                            capability_names(i.capabilities).join(",")
                        ),
                        Err(e) => println!("{}: (querycap failed: {e})", d.display()),
                    }
                }
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        "info" => {
            let dev = match pick_dev(args.get(1)) {
                Ok(d) => d,
                Err(e) => return fail(e),
            };
            match querycap(&dev) {
                Ok(i) => {
                    println!("path:        {}", i.path.display());
                    println!("driver:      {}", i.driver);
                    println!("card:        {}", i.card);
                    println!("bus_info:    {}", i.bus_info);
                    println!("version:     0x{:08x}", i.version);
                    println!("capabilities: 0x{:08x}", i.capabilities);
                    println!(
                        "caps:        {}",
                        capability_names(i.capabilities).join(", ")
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => fail(format!("querycap: {e}")),
            }
        }
        "caps" => {
            let dev = match pick_dev(args.get(1)) {
                Ok(d) => d,
                Err(e) => return fail(e),
            };
            match querycap(&dev) {
                Ok(i) => {
                    for c in capability_names(i.capabilities) {
                        println!("{c}");
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => fail(format!("querycap: {e}")),
            }
        }
        "controls" => {
            let dev = match pick_dev(args.get(1)) {
                Ok(d) => d,
                Err(e) => return fail(e),
            };
            match list_controls(&dev) {
                Ok(ctrls) => {
                    for c in ctrls {
                        println!(
                            "{:#010x} {:<32} value={:<8} min={} max={} step={} default={}",
                            c.id, c.name, c.value, c.minimum, c.maximum, c.step, c.default
                        );
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => fail(format!("controls: {e}")),
            }
        }
        "get" => {
            let (Some(dev_a), Some(ctrl_a)) = (args.get(1), args.get(2)) else {
                return usage();
            };
            let dev = match pick_dev(Some(dev_a)) {
                Ok(d) => d,
                Err(e) => return fail(e),
            };
            let Some(id) = resolve_control_id(ctrl_a) else {
                return fail(format!("unknown control: {ctrl_a}"));
            };
            match get_control(&dev, id) {
                Ok(c) => {
                    println!("{}: {}", c.name, c.value);
                    println!(
                        "  id={} min={} max={} step={} default={}",
                        c.id, c.minimum, c.maximum, c.step, c.default
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => fail(format!("get: {e}")),
            }
        }
        "set" => {
            let (Some(dev_a), Some(ctrl_a), Some(val_a)) = (args.get(1), args.get(2), args.get(3))
            else {
                return usage();
            };
            let dev = match pick_dev(Some(dev_a)) {
                Ok(d) => d,
                Err(e) => return fail(e),
            };
            let Some(id) = resolve_control_id(ctrl_a) else {
                return fail(format!("unknown control: {ctrl_a}"));
            };
            let Ok(value) = val_a.parse::<i32>() else {
                return fail(format!("bad value: {val_a}"));
            };
            // clamp to known range when queryable
            let clamped = match get_control(&dev, id) {
                Ok(c) => value.clamp(c.minimum, c.maximum),
                Err(_) => value,
            };
            match set_control(&dev, id, clamped) {
                Ok(()) => {
                    println!("set {} = {}", ctrl_a, clamped);
                    ExitCode::SUCCESS
                }
                Err(e) => fail(format!("set: {e}")),
            }
        }
        "formats" => {
            let dev = match pick_dev(args.get(1)) {
                Ok(d) => d,
                Err(e) => return fail(e),
            };
            match list_formats(&dev) {
                Ok(fmts) => {
                    for f in fmts {
                        println!("{}", f.pixelformat);
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => fail(format!("formats: {e}")),
            }
        }
        _ => usage(),
    }
}
