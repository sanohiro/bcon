//! Capture on the GL thread, then encode and publish with the session user's credentials.
use anyhow::{anyhow, ensure, Context, Result};
use glow::HasContext;
use nix::unistd::{Uid, User};
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::JoinHandle;

fn pixel_bytes(width: u32, height: u32) -> Result<usize> {
    let size = u64::from(width) * u64::from(height);
    ensure!(
        size > 0 && size <= 64 * 1024 * 1024,
        "invalid screenshot dimensions"
    );
    Ok(size as usize * 4)
}

pub fn capture(
    gl: &glow::Context,
    width: u32,
    height: u32,
    rotation: u32,
    directory: &str,
    login_uid: Option<u32>,
) -> Result<JoinHandle<Result<()>>> {
    let uid = Uid::effective();
    let uid = if uid.is_root() {
        Uid::from_raw(
            login_uid
                .filter(|uid| *uid != 0)
                .context("no non-root login for this pane")?,
        )
    } else {
        uid
    };
    let mut pixels = vec![0; pixel_bytes(width, height)?];
    unsafe {
        gl.read_pixels(
            0,
            0,
            width as i32,
            height as i32,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelPackData::Slice(&mut pixels),
        );
    }
    let directory = directory.to_owned();
    Ok(std::thread::Builder::new()
        .name("bcon-screenshot".into())
        .spawn(move || {
            // Primary scanout ignores alpha. LCD glyphs store coverage there,
            // but their RGB already contains the composited background.
            for pixel in pixels.chunks_exact_mut(4) {
                pixel[3] = 255;
            }
            let user = User::from_uid(uid)?.context("unknown screenshot user")?;
            let path = match Path::new(&directory).strip_prefix("~") {
                Ok(rest) => user.dir.join(rest),
                Err(_) => PathBuf::from(directory),
            };
            let (out_w, out_h) = if matches!(rotation, 90 | 270) { (height, width) } else { (width, height) };
            let mut cmd = Command::new("/proc/self/exe");
            cmd.arg("--write-screenshot")
                .arg(&path)
                .arg(out_w.to_string())
                .arg(out_h.to_string())
                .env_clear()
                .env("HOME", &user.dir)
                .stdin(Stdio::piped())
                .stdout(Stdio::null());
            unsafe { cmd.pre_exec(crate::utils::unblock_vt_signals); }
            if Uid::effective().is_root() {
                crate::utils::isolate_child_fds(&mut cmd)?;
                use nix::unistd::{getgrouplist, setgid, setgroups, setuid};
                let groups = getgrouplist(&std::ffi::CString::new(user.name)?, user.gid)?;
                // Resolve groups before spawning. Failed credential changes abort exec.
                unsafe {
                    cmd.pre_exec(move || {
                        setgroups(&groups)?;
                        setgid(user.gid)?;
                        setuid(uid)?;
                        Ok(())
                    });
                }
            }
            let mut child = cmd.spawn()?;
            let mut stdin = child.stdin.take().context("missing screenshot pipe")?;
            let sent = write_logical_rows(&mut stdin, &pixels, width, height, rotation);
            drop(stdin);
            let status = child.wait()?;
            ensure!(status.success(), "screenshot writer exited with {status}");
            sent?;
            Ok(())
        })?)
}

// Convert bottom-up physical GL pixels to top-down logical rows without
// allocating a second framebuffer.
fn write_logical_rows(out: &mut impl Write, pixels: &[u8], w: u32, h: u32, rotation: u32) -> std::io::Result<()> {
    if rotation == 0 {
        return pixels.chunks_exact(w as usize * 4).rev().try_for_each(|row| out.write_all(row));
    }
    let (cols, rows) = if rotation == 180 { (w, h) } else { (h, w) };
    let mut line = Vec::with_capacity(cols as usize * 4);
    for y in 0..rows {
        line.clear();
        for x in 0..cols {
            let (px, py) = crate::drm::display::logical_to_physical_cursor(x as f64, y as f64, w, h, rotation);
            let index = ((h - 1 - py as u32) * w + px as u32) as usize * 4;
            line.extend_from_slice(&pixels[index..index+4]);
        }
        out.write_all(&line)?;
    }
    Ok(())
}

#[test]
fn asymmetric_capture_is_upright() {
    let pixels: Vec<_> = (1..=6u8).flat_map(|v| [v; 4]).collect();
    for (rotation, expected) in [(0, [4,5,6,1,2,3]), (90, [6,3,5,2,4,1]),
        (180, [3,2,1,6,5,4]), (270, [1,4,2,5,3,6])] {
        let mut output = Vec::new();
        write_logical_rows(&mut output, &pixels, 3, 2, rotation).unwrap();
        assert_eq!(output, expected.into_iter().flat_map(|v| [v; 4]).collect::<Vec<_>>());
    }
}

pub fn write_png(args: &[String]) -> Result<()> {
    ensure!(
        !Uid::effective().is_root(),
        "screenshot writer requires an unprivileged account"
    );
    let [directory, width, height] = args else {
        return Err(anyhow!("expected directory, width and height"));
    };
    let (width, height) = (width.parse()?, height.parse()?);
    let bytes = pixel_bytes(width, height)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    {
        let mut encoder = png::Encoder::new(file.as_file_mut(), width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        let mut stream = writer.stream_writer()?;
        let copied = std::io::copy(&mut std::io::stdin().lock().take(bytes as u64), &mut stream)?;
        ensure!(copied == bytes as u64, "incomplete screenshot frame");
        stream.finish()?;
        writer.finish()?;
    }
    let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S_%f");
    let path = Path::new(directory).join(format!(
        "bcon_screenshot_{stamp}_{}.png",
        std::process::id()
    ));
    file.persist_noclobber(&path)?;
    Ok(())
}
