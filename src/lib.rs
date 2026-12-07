// SPDX-License-Identifier: GPL-3.0-or-later
//! SigmaOS-camera-application: V4L2 camera backend.
//!
//! Real Video4Linux2 ioctls via libc (no external tools needed):
//! - device enumeration (`/dev/video*`)
//! - `VIDIOC_QUERYCAP` — card/driver/bus_info/capabilities
//! - `VIDIOC_QUERYCTRL`/`G_CTRL`/`S_CTRL` — camera controls
//!   (brightness, contrast, saturation, gain, white_balance_*, ...)
//! - `VIDIOC_ENUM_FMT` — supported pixel formats for capture
//!
//! Frame capture (REQBUFS/QBUF/DQBUF mmap streaming) is intentionally
//! out of scope for this component — this is the control/info layer
//! like `v4l2-ctl --list-devices --all --set-ctrl`.

use std::fs::OpenOptions;
use std::io;
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};

// ---- V4L2 ioctl numbers (_IOWR('V', nr, sizeof(struct))) ----
const VIDIOC_QUERYCAP: libc::c_ulong = 0x8068_5600; // _IOR('V',0,104)
const VIDIOC_ENUM_FMT: libc::c_ulong = 0xC040_5602; // _IOWR('V',2,64)
const VIDIOC_G_CTRL: libc::c_ulong = 0xC008_561B; // _IOWR('V',27,8)
const VIDIOC_S_CTRL: libc::c_ulong = 0xC008_561C; // _IOWR('V',28,8)
const VIDIOC_QUERYCTRL: libc::c_ulong = 0xC044_5624; // _IOWR('V',36,68)
const VIDIOC_QUERY_EXT_CTRL: libc::c_ulong = 0xC0E8_5667; // _IOWR('V',103,232)
const V4L2_CTRL_FLAG_NEXT_CTRL: u32 = 0x8000_0000;
const V4L2_CTRL_FLAG_NEXT_COMPOUND: u32 = 0x4000_0000;

/// `struct v4l2_capability` — 104 bytes.
#[repr(C)]
#[derive(Default)]
struct V4l2Capability {
    driver: [libc::c_char; 16],
    card: [libc::c_char; 32],
    bus_info: [libc::c_char; 32],
    version: libc::c_uint,
    capabilities: libc::c_uint,
    device_caps: libc::c_uint,
    reserved: [libc::c_uint; 3],
}

/// `struct v4l2_control` — 8 bytes (id, value) for G_CTRL/S_CTRL.
#[repr(C)]
#[derive(Default)]
struct V4l2Control {
    id: i32,
    value: i32,
}

/// `struct v4l2_queryctrl` — 68 bytes.
#[repr(C)]
#[derive(Default)]
struct V4l2QueryCtrl {
    id: u32,
    ctrl_type: u32,
    name: [libc::c_char; 32],
    minimum: i32,
    maximum: i32,
    step: i32,
    default_value: i32,
    flags: u32,
    reserved: [u32; 2],
}

/// `struct v4l2_query_ext_ctrl` — 232 bytes (extended query, supports
/// NEXT_COMPOUND enumeration flag).
#[repr(C)]
#[derive(Default)]
struct V4l2QueryExtCtrl {
    id: u32,
    ctrl_type: u32,
    name: [libc::c_char; 32],
    minimum: i64,
    maximum: i64,
    step: u64,
    default_value: i64,
    flags: u32,
    elem_size: u32,
    elems: u32,
    nr_of_dims: u32,
    dims: [u32; 4],
    reserved: [u32; 32],
}

/// `struct v4l2_fmtdesc` — 64 bytes.
#[repr(C)]
#[derive(Default)]
struct V4l2FmtDesc {
    index: u32,
    _type: u32,
    flags: u32,
    description: [libc::c_char; 32],
    pixelformat: u32,
    mbus_code: u32,
    reserved: [u32; 3],
}

/// V4L2_PIX_FMT_* constants (fourcc as LE u32).
pub const V4L2_PIX_FMT_MJPEG: u32 = u32::from_le_bytes(*b"MJPG");
pub const V4L2_PIX_FMT_YUYV: u32 = u32::from_le_bytes(*b"YUYV");
pub const V4L2_PIX_FMT_NV12: u32 = u32::from_le_bytes(*b"NV12");
pub const V4L2_PIX_FMT_RGB24: u32 = u32::from_le_bytes(*b"RGB3");
pub const V4L2_PIX_FMT_GREY: u32 = u32::from_le_bytes(*b"GREY");

/// Decode fourcc u32 → "MJPG" string.
pub fn fourcc_str(pixfmt: u32) -> String {
    let b = pixfmt.to_le_bytes();
    String::from_utf8_lossy(&b)
        .trim_end_matches('\0')
        .to_string()
}

/// Camera capabilities bit flags.
pub mod caps {
    pub const VIDEO_CAPTURE: u32 = 0x0000_0001;
    pub const VIDEO_OUTPUT: u32 = 0x0000_0002;
    pub const VIDEO_OVERLAY: u32 = 0x0000_0004;
    pub const VIDEO_CSCOLOR: u32 = 0x0000_0010;
    pub const VIDEO_CLIPPING: u32 = 0x0000_0020;
    pub const VIDEO_CHROMA_KEY: u32 = 0x0000_0040;
    pub const VIDEO_SLICED_VBI: u32 = 0x0000_0100;
    pub const VIDEO_SCALED_VBI: u32 = 0x0000_0200;
    pub const VIDEO_TUNER: u32 = 0x0000_0400;
    pub const VIDEO_ALSA: u32 = 0x0000_0800;
    pub const VIDEO_FM_TUNER: u32 = 0x0000_1000;
    pub const VIDEO_STREAMING: u32 = 0x0400_0000;
    pub const VIDEO_EXT_PIX_FORMAT: u32 = 0x0800_0000;
}

/// Human-readable capability list.
pub fn capability_names(bits: u32) -> Vec<&'static str> {
    let mut out = Vec::new();
    for (bit, name) in [
        (caps::VIDEO_CAPTURE, "capture"),
        (caps::VIDEO_OUTPUT, "output"),
        (caps::VIDEO_OVERLAY, "overlay"),
        (caps::VIDEO_STREAMING, "streaming"),
        (caps::VIDEO_EXT_PIX_FORMAT, "extended-pixfmt"),
        (caps::VIDEO_TUNER, "tuner"),
        (caps::VIDEO_FM_TUNER, "fm-tuner"),
    ] {
        if bits & bit != 0 {
            out.push(name);
        }
    }
    out
}

/// Device info from QUERYCAP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    /// Device node path.
    pub path: PathBuf,
    /// Driver name.
    pub driver: String,
    /// Card description.
    pub card: String,
    /// Bus info.
    pub bus_info: String,
    /// Driver version (hex).
    pub version: u32,
    /// Capabilities bitmask.
    pub capabilities: u32,
}

/// A camera control.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Control {
    /// Control id (V4L2_CID_*).
    pub id: u32,
    /// Name.
    pub name: String,
    /// Current value (after G_CTRL).
    pub value: i32,
    /// Min.
    pub minimum: i32,
    /// Max.
    pub maximum: i32,
    /// Step.
    pub step: i32,
    /// Default.
    pub default: i32,
}

/// A supported pixel format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Format {
    /// Fourcc string ("MJPG", "YUYV", ...).
    pub pixelformat: String,
}

/// Enumerate `/dev/video*` nodes (sorted).
pub fn list_devices() -> io::Result<Vec<PathBuf>> {
    let mut devs = Vec::new();
    if let Ok(rd) = std::fs::read_dir("/dev") {
        for e in rd.flatten() {
            let name = e.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("video") && name[5..].chars().all(|c| c.is_ascii_digit()) {
                devs.push(e.path());
            }
        }
    }
    devs.sort();
    Ok(devs)
}

fn cstr(buf: &[libc::c_char]) -> String {
    let bytes: Vec<u8> = buf.iter().map(|&c| c as u8).collect();
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).to_string()
}

fn ioctl<T>(fd: libc::c_int, req: libc::c_ulong, arg: &mut T) -> io::Result<()> {
    let ret = unsafe { libc::ioctl(fd, req, arg as *mut T) };
    if ret < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// QUERYCAP a device node.
pub fn querycap(path: &Path) -> io::Result<DeviceInfo> {
    let f = OpenOptions::new().read(true).write(true).open(path)?;
    let fd = f.as_raw_fd();
    let mut cap = V4l2Capability::default();
    ioctl(fd, VIDIOC_QUERYCAP, &mut cap)?;
    Ok(DeviceInfo {
        path: path.to_path_buf(),
        driver: cstr(&cap.driver),
        card: cstr(&cap.card),
        bus_info: cstr(&cap.bus_info),
        version: cap.version,
        capabilities: cap.capabilities,
    })
}

/// V4L2 control class bases (linux/v4l2-controls.h).
pub const CTRL_CLASSES: [u32; 14] = [
    0x0098_0000, // USER
    0x0099_0000, // CODEC
    0x009a_0000, // CAMERA
    0x009b_0000, // FM_TX
    0x009c_0000, // FLASH
    0x009d_0000, // JPEG
    0x009e_0000, // IMAGE_SOURCE
    0x009f_0000, // IMAGE_PROC
    0x00a0_0000, // DV
    0x00a1_0000, // FM_RX
    0x00a2_0000, // RF_TUNER
    0x00a3_0000, // DETECT
    0x00a4_0000, // CODEC_STATELESS
    0x00a5_0000, // COLORIMETRY
];

/// V4L2_CID_BASE (USER class | 0x900).
pub const CID_BASE: u32 = 0x0098_0900;

/// Enumerate all controls via VIDIOC_QUERY_EXT_CTRL with the
/// NEXT_COMPOUND flag — returns successive control ids until EINVAL.
/// Best-effort G_CTRL for the current value (skipped for compound
/// controls where G_CTRL doesn't apply).
pub fn list_controls(path: &Path) -> io::Result<Vec<Control>> {
    let f = OpenOptions::new().read(true).write(true).open(path)?;
    let fd = f.as_raw_fd();
    let mut out = Vec::new();
    // two passes: NEXT_CTRL walks simple controls, NEXT_COMPOUND walks
    // compound ones — merge both (dedup by id).
    for flag in [V4L2_CTRL_FLAG_NEXT_CTRL, V4L2_CTRL_FLAG_NEXT_COMPOUND] {
        let mut id = flag;
        for _ in 0..2048 {
            let mut q = V4l2QueryExtCtrl {
                id,
                ..Default::default()
            };
            match ioctl(fd, VIDIOC_QUERY_EXT_CTRL, &mut q) {
                Ok(()) => {
                    let real_id = q.id & 0x3fff_ffff;
                    if !out.iter().any(|c: &Control| c.id == real_id) {
                        let mut c = V4l2Control {
                            id: real_id as i32,
                            value: 0,
                        };
                        let value = ioctl(fd, VIDIOC_G_CTRL, &mut c)
                            .map(|_| c.value)
                            .unwrap_or(q.default_value as i32);
                        out.push(Control {
                            id: real_id,
                            name: cstr(&q.name),
                            value,
                            minimum: q.minimum as i32,
                            maximum: q.maximum as i32,
                            step: q.step as i32,
                            default: q.default_value as i32,
                        });
                    }
                    id = real_id | flag;
                }
                Err(e) if e.raw_os_error() == Some(libc::EINVAL) => break,
                Err(e) => return Err(e),
            }
        }
    }
    Ok(out)
}

/// Set a control by id.
pub fn set_control(path: &Path, id: u32, value: i32) -> io::Result<()> {
    let f = OpenOptions::new().read(true).write(true).open(path)?;
    let fd = f.as_raw_fd();
    let mut c = V4l2Control {
        id: id as i32,
        value,
    };
    ioctl(fd, VIDIOC_S_CTRL, &mut c)
}

/// Get a control by id (queries range first).
pub fn get_control(path: &Path, id: u32) -> io::Result<Control> {
    let f = OpenOptions::new().read(true).write(true).open(path)?;
    let fd = f.as_raw_fd();
    let mut q = V4l2QueryCtrl {
        id,
        ..Default::default()
    };
    ioctl(fd, VIDIOC_QUERYCTRL, &mut q)?;
    let mut c = V4l2Control {
        id: id as i32,
        value: 0,
    };
    ioctl(fd, VIDIOC_G_CTRL, &mut c)?;
    Ok(Control {
        id: q.id,
        name: cstr(&q.name),
        value: c.value,
        minimum: q.minimum,
        maximum: q.maximum,
        step: q.step,
        default: q.default_value,
    })
}

/// Enumerate capture formats.
pub fn list_formats(path: &Path) -> io::Result<Vec<Format>> {
    let f = OpenOptions::new().read(true).write(true).open(path)?;
    let fd = f.as_raw_fd();
    let mut out = Vec::new();
    for index in 0..64u32 {
        let mut fmt = V4l2FmtDesc {
            index,
            _type: 1, // V4L2_BUF_TYPE_VIDEO_CAPTURE
            ..Default::default()
        };
        match ioctl(fd, VIDIOC_ENUM_FMT, &mut fmt) {
            Ok(()) => out.push(Format {
                pixelformat: fourcc_str(fmt.pixelformat),
            }),
            Err(e) if e.raw_os_error() == Some(libc::EINVAL) => break,
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

/// Standard USER-class control names (V4L2_CID_BASE + offset),
/// from linux/v4l2-controls.h.
pub fn user_control_name(offset: u32) -> Option<&'static str> {
    Some(match offset {
        0 => "brightness",
        1 => "contrast",
        2 => "saturation",
        3 => "hue",
        5 => "audio_volume",
        6 => "audio_balance",
        7 => "audio_bass",
        8 => "audio_treble",
        9 => "audio_mute",
        10 => "audio_loudness",
        11 => "black_level",
        12 => "auto_white_balance",
        13 => "do_white_balance",
        14 => "red_balance",
        15 => "blue_balance",
        16 => "gamma",
        17 => "exposure",
        18 => "autogain",
        19 => "gain",
        20 => "hflip",
        21 => "vflip",
        24 => "power_line_frequency",
        25 => "hue_auto",
        26 => "white_balance_temperature",
        27 => "sharpness",
        28 => "backlight_compensation",
        29 => "chroma_agc",
        30 => "color_killer",
        31 => "colorfx",
        32 => "autobrightness",
        33 => "band_stop_filter",
        34 => "rotate",
        35 => "bg_color",
        36 => "chroma_gain",
        37 => "illuminators_1",
        38 => "illuminators_2",
        39 => "min_buffers_for_capture",
        40 => "min_buffers_for_output",
        41 => "alpha_component",
        42 => "colorfx_cbcr",
        43 => "colorfx_rgb",
        _ => return None,
    })
}

/// CAMERA class base (0x009a | 0x900).
pub const CAMERA_CLASS_BASE: u32 = 0x009a_0900;

/// Common CAMERA-class control names.
fn camera_control_name(offset: u32) -> Option<&'static str> {
    Some(match offset {
        1 => "exposure_auto",
        2 => "exposure_absolute",
        3 => "exposure_auto_priority",
        4 => "pan_relative",
        5 => "tilt_relative",
        8 => "pan_absolute",
        9 => "tilt_absolute",
        10 => "focus_absolute",
        11 => "focus_relative",
        12 => "focus_auto",
        13 => "zoom_absolute",
        14 => "zoom_relative",
        15 => "zoom_continuous",
        16 => "focus_exposure_lock",
        17 => "iris_absolute",
        18 => "iris_relative",
        _ => return None,
    })
}

/// Resolve a control name to its V4L2 id.
/// Accepts "brightness" (USER class), camera names like
/// "exposure_auto", or hex "0x00980900".
pub fn resolve_control_id(name: &str) -> Option<u32> {
    if let Some(hex) = name.strip_prefix("0x") {
        return u32::from_str_radix(hex, 16).ok();
    }
    for off in 0..1024u32 {
        if user_control_name(off) == Some(name) {
            return Some(CID_BASE + off);
        }
        if camera_control_name(off) == Some(name) {
            return Some(CAMERA_CLASS_BASE + off);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fourcc_decode() {
        assert_eq!(fourcc_str(V4L2_PIX_FMT_MJPEG), "MJPG");
        assert_eq!(fourcc_str(V4L2_PIX_FMT_YUYV), "YUYV");
        assert_eq!(fourcc_str(V4L2_PIX_FMT_NV12), "NV12");
    }

    #[test]
    fn caps_names() {
        let names = capability_names(caps::VIDEO_CAPTURE | caps::VIDEO_STREAMING);
        assert!(names.contains(&"capture"));
        assert!(names.contains(&"streaming"));
        assert!(!names.contains(&"tuner"));
    }

    #[test]
    fn list_devices_shape() {
        let devs = list_devices().unwrap();
        for d in &devs {
            assert!(d.to_string_lossy().starts_with("/dev/video"));
        }
        // on this host video0/video1 exist
        if Path::new("/dev/video0").exists() {
            assert!(devs.contains(&PathBuf::from("/dev/video0")));
        }
    }

    #[test]
    fn querycap_real_device() {
        let devs = list_devices().unwrap();
        if devs.is_empty() {
            eprintln!("skip: no /dev/video*");
            return;
        }
        let info = querycap(&devs[0]).expect("querycap");
        assert!(!info.card.is_empty() || !info.driver.is_empty());
        eprintln!(
            "device: {} {} caps={:x}",
            info.card, info.driver, info.capabilities
        );
    }

    #[test]
    fn controls_real_device() {
        let devs = list_devices().unwrap();
        if devs.is_empty() {
            return;
        }
        if let Ok(ctrls) = list_controls(&devs[0]) {
            eprintln!("{} controls on {}", ctrls.len(), devs[0].display());
            for c in ctrls.iter().take(3) {
                eprintln!(
                    "  id={:#x} {} val={} range={}..{}",
                    c.id, c.name, c.value, c.minimum, c.maximum
                );
            }
        }
    }

    #[test]
    fn formats_real_device() {
        let devs = list_devices().unwrap();
        if devs.is_empty() {
            return;
        }
        if let Ok(fmts) = list_formats(&devs[0]) {
            eprintln!(
                "formats on {}: {:?}",
                devs[0].display(),
                fmts.iter().map(|f| &f.pixelformat).collect::<Vec<_>>()
            );
        }
    }
}
