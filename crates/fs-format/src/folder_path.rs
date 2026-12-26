pub fn normalize_folder_path(path: &str) -> Result<String, &'static str> {
    let path = path.replace('\\', "/");

    if path.starts_with('/') {
        return Err("folder_path_absolute_not_allowed");
    }

    let path = path.trim_matches('/');
    if path.is_empty() {
        return Ok(String::new());
    }

    let mut normalized = Vec::new();
    for segment in path.split('/') {
        if segment.is_empty() {
            return Err("folder_path_empty_segment");
        }
        if matches!(segment, "." | "..") {
            return Err("folder_path_traversal_not_allowed");
        }
        normalized.push(segment);
    }

    Ok(normalized.join("/"))
}
