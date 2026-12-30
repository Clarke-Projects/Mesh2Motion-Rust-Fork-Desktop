//! Offline preview poster generation; never runs at application startup.
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
};

const FILTER: &str = "select=eq(n\\,2),scale=100:120:force_original_aspect_ratio=decrease,pad=100:120:(ow-iw)/2:(oh-ih)/2";

fn videos(dir: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            videos(&entry.path(), out)?;
        } else if kind.is_file()
            && entry
                .path()
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("mp4"))
        {
            out.push(entry.path());
        }
    }
    Ok(())
}

/// Returns true only when the poster was generated, false when it was fresh.
fn generate(video: &Path) -> io::Result<bool> {
    let poster = video.with_extension("webp");
    let video_time = fs::metadata(video)?.modified()?;
    match fs::symlink_metadata(&poster) {
        Ok(info) => {
            if !info.is_file() {
                return Err(io::Error::other("poster must be a regular file"));
            }
            if info.len() != 0 && info.modified()? >= video_time {
                return Ok(false);
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    // Encode beside the destination, so a failed decode never destroys an
    // existing poster. create_new refuses collisions and existing symlinks.
    let parent = video
        .parent()
        .ok_or_else(|| io::Error::other("missing video parent"))?;
    let (temporary, _file) = (0..100)
        .find_map(|index| {
            let path = parent.join(format!(".m2m-poster-{}-{index}.webp", std::process::id()));
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(file) => Some(Ok((path, file))),
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => None,
                Err(err) => Some(Err(err)),
            }
        })
        .ok_or_else(|| io::Error::other("no free temporary poster path"))??;
    drop(_file);
    let result = (|| {
        let output = Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-i"])
            .arg(video)
            .args(["-vf", FILTER, "-frames:v", "1", "-q:v", "70", "-y"])
            .arg(&temporary)
            .output()?;
        if !output.status.success() {
            return Err(io::Error::other(
                String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            ));
        }
        if fs::metadata(&temporary)?.len() == 0 {
            return Err(io::Error::other("ffmpeg produced no poster frame"));
        }
        fs::rename(&temporary, &poster)?;
        Ok(true)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn run(root: &Path) -> io::Result<bool> {
    let status = Command::new("ffmpeg")
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if !status.success() {
        return Err(io::Error::other(
            "ffmpeg is required to generate preview posters",
        ));
    }
    let mut files = Vec::new();
    videos(root, &mut files)?;
    files.sort();
    let (mut generated, mut skipped, mut failed) = (0, 0, 0);
    for video in files {
        match generate(&video) {
            Ok(true) => generated += 1,
            Ok(false) => skipped += 1,
            Err(err) => {
                failed += 1;
                eprintln!(
                    "FAILED {} {err}",
                    video.strip_prefix(root).unwrap_or(&video).display()
                );
            }
        }
    }
    println!("preview posters: {generated} generated, {skipped} up to date, {failed} failed");
    Ok(failed == 0)
}

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let root = match args.next() {
        None => Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../native-assets/animpreviews"),
        Some(flag) if flag == "--root" => match (args.next(), args.next()) {
            (Some(path), None) => PathBuf::from(path),
            _ => {
                eprintln!("Usage: m2m-preview-posters [--root DIRECTORY]");
                return ExitCode::FAILURE;
            }
        },
        _ => {
            eprintln!("Usage: m2m-preview-posters [--root DIRECTORY]");
            return ExitCode::FAILURE;
        }
    };
    match run(&root) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(err) => {
            eprintln!("ERROR {err}");
            ExitCode::FAILURE
        }
    }
}
