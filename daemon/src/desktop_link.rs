use anyhow::Result;
use std::path::Path;

pub fn sanitize_filename(name: &str) -> String {
    name.replace(['/', '\0'], "_")
}

pub fn icon_for_google_mime(mime_type: &str) -> &'static str {
    match mime_type {
        "application/vnd.google-apps.document" => "x-office-document",
        "application/vnd.google-apps.spreadsheet" => "x-office-spreadsheet",
        "application/vnd.google-apps.presentation" => "x-office-presentation",
        "application/vnd.google-apps.drawing" => "image-x-generic",
        "application/vnd.google-apps.form" => "x-office-document",
        _ => "text-html",
    }
}

pub fn write_desktop_link(
    dest_path: &Path,
    title: &str,
    web_view_link: &str,
    mime_type: &str,
    drive_id: &str,
) -> Result<()> {
    if let Some(parent) = dest_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let icon = icon_for_google_mime(mime_type);
    let safe_title = title.replace(['\n', '\r'], " ");
    let content = format!(
        "[Desktop Entry]\n\
         Type=Link\n\
         Name={safe_title}\n\
         URL={web_view_link}\n\
         Icon={icon}\n\
         X-DriveSync-Id={drive_id}\n"
    );

    std::fs::write(dest_path, content)?;
    Ok(())
}
