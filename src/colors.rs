//! Sample a full loop for Noctalia's native wallpaper palette generator.
use crate::{
    asca::{Anim, Atlas},
    gl::axis_map,
};
use asca_wallpaper::settings::{self, Selection};
use std::{
    ffi::OsStr,
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::Duration,
};

const TILE_WIDTH: usize = 224;
const TILE_HEIGHT: usize = 140;

pub fn sync() -> io::Result<()> {
    let path = settings::library()?.join(Selection::read()?.animation);
    let sample = cached_sample(&path)?;

    // Noctalia and the player may start in either order at login.
    let mut retries = 10;
    let current = loop {
        match noctalia([OsStr::new("wallpaper-get")]) {
            Err(error) if error.kind() == io::ErrorKind::NotConnected && retries > 0 => {
                retries -= 1;
                thread::sleep(Duration::from_millis(200));
            }
            result => break result?,
        }
    };
    if Path::new(current.trim_end_matches('\n')) != sample {
        noctalia([OsStr::new("wallpaper-set"), sample.as_os_str()])?;
    }
    Ok(())
}

fn noctalia<const N: usize>(args: [&OsStr; N]) -> io::Result<String> {
    let output = Command::new("noctalia").arg("msg").args(args).output()?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let message = String::from_utf8_lossy(&output.stderr);
    Err(io::Error::new(
        io::ErrorKind::NotConnected,
        message.trim().to_owned(),
    ))
}

pub fn cached_sample(path: &Path) -> io::Result<PathBuf> {
    let metadata = fs::metadata(path)?;
    let mut key = DefaultHasher::new();
    (1, path, metadata.len(), metadata.modified()?).hash(&mut key);
    let directory = settings::cache()?.join("colors");
    let sample = directory.join(format!("asca-{:016x}.ppm", key.finish()));
    if !sample.is_file() {
        let image = sample_loop(path)?;
        fs::create_dir_all(directory)?;
        let temporary = sample.with_extension(format!("{}.tmp", std::process::id()));
        let result = fs::write(&temporary, image).and_then(|_| fs::rename(&temporary, &sample));
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
        result?;
    }
    Ok(sample)
}

fn sample_loop(path: &Path) -> io::Result<Vec<u8>> {
    let (mut anim, atlas) = Anim::open(path)?;
    if anim.cols == 0 || anim.rows == 0 || atlas.w == 0 || atlas.h == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "empty animation or atlas",
        ));
    }
    let xs = axis_samples::<TILE_WIDTH>(atlas.w, anim.cols);
    let ys = axis_samples::<TILE_HEIGHT>(atlas.h, anim.rows);
    let (width, height) = (2 * TILE_WIDTH, 2 * TILE_HEIGHT);
    let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();
    let header = ppm.len();
    ppm.resize(header + width * height * 3, 0);

    // Four evenly spaced frames keep brief changes from recolouring the desktop mid-loop.
    for tile in 0..4 {
        anim.seek(anim.frames * (2 * tile + 1) / 8)?;
        for (y, rows) in ys.iter().enumerate() {
            for (x, columns) in xs.iter().enumerate() {
                let mut rgb = [0; 3];
                for &(row, v) in rows {
                    for &(column, u) in columns {
                        add_pixel(&anim, &atlas, row * anim.cols + column, u, v, &mut rgb)?;
                    }
                }
                let offset =
                    header + 3 * ((y + tile / 2 * TILE_HEIGHT) * width + x + tile % 2 * TILE_WIDTH);
                for (channel, value) in rgb.into_iter().enumerate() {
                    ppm[offset + channel] = ((value + 510) / 1020) as u8;
                }
            }
        }
    }
    Ok(ppm)
}

fn axis_samples<const N: usize>(pixels: usize, cells: usize) -> [[(usize, usize); 2]; N] {
    let map = axis_map(pixels, cells);
    std::array::from_fn(|i| {
        std::array::from_fn(|sample| {
            let position = ((4 * i + 2 * sample + 1) * pixels / (4 * N)) * 4;
            let [cell_lo, cell_hi, offset_lo, offset_hi] =
                map[position..position + 4].try_into().unwrap();
            (
                u16::from_le_bytes([cell_lo, cell_hi]) as usize,
                u16::from_le_bytes([offset_lo, offset_hi]) as usize,
            )
        })
    })
}

fn add_pixel(
    anim: &Anim,
    atlas: &Atlas,
    cell: usize,
    u: usize,
    v: usize,
    rgb: &mut [u32; 3],
) -> io::Result<()> {
    let glyph = u16::from_le_bytes([anim.glyph[cell * 2], anim.glyph[cell * 2 + 1]]) as usize;
    let coverage = atlas
        .cov
        .get((glyph * atlas.ch + v) * atlas.cw + u)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing glyph coverage"))?;
    let coverage = u32::from(*coverage);
    for (channel, value) in rgb.iter_mut().enumerate() {
        let index = cell * 3 + channel;
        *value +=
            u32::from(anim.fg[index]) * coverage + u32::from(anim.bg[index]) * (255 - coverage);
    }
    Ok(())
}
