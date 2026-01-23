use anyhow::{Context, Result};
use quick_xml::events::Event;
use quick_xml::{Reader, Writer};
use std::env;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};

fn main() -> Result<()> {
    let args: Vec<String> = env::args().collect();
    let remove_images = args.len() == 1;

    let directories = if remove_images {
        Vec::new()
    } else {
        let mut dirs = Vec::new();
        for dir_path in &args[1..] {
            let path = PathBuf::from(dir_path);
            if !path.exists() {
                eprintln!(
                    "Warning: Directory '{}' does not exist, skipping.",
                    dir_path
                );
                continue;
            }
            if !path.is_dir() {
                eprintln!("Warning: '{}' is not a directory, skipping.", dir_path);
                continue;
            }
            let canonical = path
                .canonicalize()
                .context(format!("Failed to canonicalize path: {}", dir_path))?;
            dirs.push(canonical);
        }

        if dirs.is_empty() {
            eprintln!("Error: No valid directories provided.");
            std::process::exit(1);
        }

        dirs
    };

    let home = env::var("HOME").context("Failed to get HOME environment variable")?;
    let recent_file_path = PathBuf::from(home)
        .join(".local")
        .join("share")
        .join("recently-used.xbel");

    if !recent_file_path.exists() {
        eprintln!(
            "Error: GNOME recent files list not found at {}",
            recent_file_path.display()
        );
        std::process::exit(1);
    }

    let xml_content =
        fs::read_to_string(&recent_file_path).context("Failed to read recently-used.xbel file")?;

    let filter: Box<dyn Fn(&Path) -> bool> = if remove_images {
        Box::new(is_image_file)
    } else {
        let dirs = directories.clone();
        Box::new(move |path| should_remove(path, &dirs))
    };

    let filtered_xml = remove_entries(&xml_content, &filter)?;

    fs::write(&recent_file_path, filtered_xml)
        .context("Failed to write updated recently-used.xbel file")?;

    if remove_images {
        println!("Successfully removed all image file entries.");
    } else {
        println!(
            "Successfully removed entries from {} director{}.",
            directories.len(),
            if directories.len() == 1 { "y" } else { "ies" }
        );
    }

    Ok(())
}

fn remove_entries<F>(xml_content: &str, should_remove: &F) -> Result<String>
where
    F: Fn(&Path) -> bool,
{
    let mut reader = Reader::from_str(xml_content);
    reader.trim_text(false);

    let mut writer = Writer::new(Cursor::new(Vec::new()));
    let mut buf = Vec::new();

    let mut skip_bookmark = false;
    let mut bookmark_depth = 0;
    let mut current_depth = 0;
    let mut removed_count = 0;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Eof) => break,
            Ok(Event::Start(e)) => {
                current_depth += 1;

                if e.name().as_ref() == b"bookmark" {
                    bookmark_depth = current_depth;
                    if let Some(href) = e.attributes().find_map(|a| {
                        if let Ok(attr) = a {
                            if attr.key.as_ref() == b"href" {
                                return Some(attr.value.to_vec());
                            }
                        }
                        None
                    }) {
                        let href_str = String::from_utf8_lossy(&href);
                        if let Some(file_path) = decode_file_uri(&href_str) {
                            if should_remove(&file_path) {
                                skip_bookmark = true;
                                removed_count += 1;
                            }
                        }
                    }
                }

                if !skip_bookmark {
                    writer
                        .write_event(Event::Start(e.to_owned()))
                        .context("Failed to write start event")?;
                }
            }
            Ok(Event::End(e)) => {
                if !skip_bookmark {
                    writer
                        .write_event(Event::End(e.to_owned()))
                        .context("Failed to write end event")?;
                }

                if skip_bookmark && current_depth == bookmark_depth {
                    skip_bookmark = false;
                }

                current_depth -= 1;
            }
            Ok(Event::Empty(e)) => {
                current_depth += 1;

                if e.name().as_ref() == b"bookmark" {
                    bookmark_depth = current_depth;
                    if let Some(href) = e.attributes().find_map(|a| {
                        if let Ok(attr) = a {
                            if attr.key.as_ref() == b"href" {
                                return Some(attr.value.to_vec());
                            }
                        }
                        None
                    }) {
                        let href_str = String::from_utf8_lossy(&href);
                        if let Some(file_path) = decode_file_uri(&href_str) {
                            if should_remove(&file_path) {
                                skip_bookmark = true;
                                removed_count += 1;
                            }
                        }
                    }
                }

                if !skip_bookmark {
                    writer
                        .write_event(Event::Empty(e.to_owned()))
                        .context("Failed to write empty event")?;
                }

                if skip_bookmark && current_depth == bookmark_depth {
                    skip_bookmark = false;
                }

                current_depth -= 1;
            }
            Ok(e) => {
                if !skip_bookmark {
                    writer
                        .write_event(e.to_owned())
                        .context("Failed to write event")?;
                }
            }
            Err(e) => {
                return Err(anyhow::anyhow!(
                    "Error parsing XML at position {}: {:?}",
                    reader.buffer_position(),
                    e
                ));
            }
        }

        buf.clear();
    }

    println!("Removed {} entries from recent files.", removed_count);

    let result = writer.into_inner().into_inner();
    String::from_utf8(result).context("Failed to convert XML to UTF-8")
}

fn decode_file_uri(uri: &str) -> Option<PathBuf> {
    if let Some(path_str) = uri.strip_prefix("file://") {
        match urlencoding::decode(path_str) {
            Ok(decoded) => Some(PathBuf::from(decoded.to_string())),
            Err(_) => Some(PathBuf::from(path_str)),
        }
    } else {
        None
    }
}

fn should_remove(file_path: &Path, directories: &[PathBuf]) -> bool {
    for dir in directories {
        if file_path.starts_with(dir) {
            return true;
        }
    }
    false
}

fn is_image_file(file_path: &Path) -> bool {
    if let Some(ext) = file_path.extension() {
        let ext_lower = ext.to_string_lossy().to_lowercase();
        matches!(
            ext_lower.as_str(),
            "jpg" | "jpeg" | "png" | "gif" | "bmp" | "tiff" | "tif" | "webp" | "svg" | "ico"
        )
    } else {
        false
    }
}
