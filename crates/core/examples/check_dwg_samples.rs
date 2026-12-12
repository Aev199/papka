//! Opt-in test against LibreDWG test/test-data; see docs/UI_POLISH_PLAN_2026_12.md.
//! Reads locally supplied fixtures only. A child process isolates Papka's profile.
use filemanager_core::{dwg, thumbnail};
use std::{env, error::Error, io, path::PathBuf, process::Command};

const SAMPLES: &[(&str, u32, u32)] = &[
    ("example_r13", 216, 140),
    ("example_r14", 216, 140),
    ("example_2000", 184, 126),
    ("example_2004", 216, 140),
    ("example_2007", 672, 448),
    ("example_2010", 672, 448),
    ("example_2013", 670, 448),
    ("example_2018", 852, 448),
    ("sample_2000", 180, 88),
    ("sample_2018", 597, 448),
    ("r14/v", 180, 116),
    ("2000/entities-2d", 180, 92),
    ("2000/entities-3d", 180, 91),
    ("2013/Polyline", 256, 109),
    // These two have a header entry only, with no BMP or PNG.
    ("2007/block_acad2027", 0, 0),
    ("2018/Point", 0, 0),
];

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let root = PathBuf::from(args.next().ok_or("Pass the LibreDWG test/test-data folder")?);
    let Some(profile) = args.next() else {
        let profile = tempfile::tempdir()?;
        let status = Command::new(env::current_exe()?)
            .arg(root)
            .arg(profile.path())
            .env("LOCALAPPDATA", profile.path())
            .status()?;
        if !status.success() {
            return Err("DWG sample check failed".into());
        }
        return Ok(());
    };
    let profile = PathBuf::from(profile);
    if env::var_os("LOCALAPPDATA").as_deref() != Some(profile.as_os_str())
        || profile.read_dir()?.next().is_some()
    {
        return Err("Expected an empty temporary profile".into());
    }
    let cache = thumbnail::cache_dir();
    for &(name, width, height) in SAMPLES {
        let path = root.join(format!("{name}.dwg"));
        println!("Checking {name}.dwg");
        if width == 0 {
            for err in [
                dwg::preview(&path).unwrap_err(),
                thumbnail::thumbnail(&path, 160).unwrap_err(),
                thumbnail::thumbnail(&path, 512).unwrap_err(),
            ] {
                assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{name}");
                assert_eq!(err.to_string(), "В файле DWG нет картинки предпросмотра");
            }
            for edge in [160, 512] {
                assert!(!thumbnail::cache_path(&cache, &path, edge)?.exists());
            }
            continue;
        }
        let picture = dwg::preview(&path)?;
        assert_eq!((picture.width(), picture.height()), (width, height), "{name}");
        for edge in [160, 512] {
            let png = thumbnail::thumbnail(&path, edge)?;
            thumbnail::validate_cached(&png, edge)?;
            let (w, h) = image::image_dimensions(&png)?;
            assert!(w > 0 && h > 0 && w <= edge && h <= edge);
            let modified = png.metadata()?.modified()?;
            assert_eq!(thumbnail::thumbnail(&path, edge)?, png);
            assert_eq!(png.metadata()?.modified()?, modified, "Rewrote {name}");
        }
    }
    println!("{} DWG samples checked at 160 and 512 px", SAMPLES.len());
    Ok(())
}
