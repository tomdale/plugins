use nodejs_package_json::{PackageJson, VersionProtocol};
use proto_pdk_api::{AnyResult, VirtualPath};
use starbase_utils::{
    fs,
    json::{self, JsonMap, JsonValue},
};

const DEPENDENCY_FIELDS: &[&str] = &[
    "dependencies",
    "devDependencies",
    "optionalDependencies",
    "peerDependencies",
    "resolutions",
    "catalog",
];

const DEV_ENGINE_FIELDS: &[&str] = &["cpu", "libc", "os", "packageManager", "runtime"];

pub fn parse_package_json(content: &str) -> Option<PackageJson> {
    let mut package_json = json::parse::<JsonValue>(content).ok()?;

    normalize_version_protocol_fields(&mut package_json);

    serde_json::from_value(package_json).ok()
}

pub fn extract_valid_version_protocol(version_protocol: &VersionProtocol) -> Option<String> {
    if matches!(
        version_protocol,
        VersionProtocol::Range(_) | VersionProtocol::Requirement(_) | VersionProtocol::Version(_)
    ) {
        Some(version_protocol.to_string())
    } else {
        None
    }
}

pub fn extract_version_from_text(content: &str) -> Option<&str> {
    for line in content.lines() {
        let line = line.trim();

        if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
            continue;
        } else {
            return Some(line);
        }
    }

    None
}

fn normalize_version_protocol_fields(package_json: &mut JsonValue) {
    let Some(root) = package_json.as_object_mut() else {
        return;
    };

    for field in DEPENDENCY_FIELDS {
        if let Some(value) = root.get_mut(*field) {
            normalize_version_map(value);
        }
    }

    if let Some(catalogs) = root.get_mut("catalogs").and_then(JsonValue::as_object_mut) {
        for catalog in catalogs.values_mut() {
            normalize_version_map(catalog);
        }
    }

    if let Some(engines) = root.get_mut("engines") {
        normalize_version_map(engines);
    }

    if let Some(dev_engines) = root
        .get_mut("devEngines")
        .and_then(JsonValue::as_object_mut)
    {
        for field in DEV_ENGINE_FIELDS {
            if let Some(value) = dev_engines.get_mut(*field) {
                normalize_dev_engine(value);
            }
        }
    }
}

fn normalize_version_map(value: &mut JsonValue) {
    let Some(map) = value.as_object_mut() else {
        return;
    };

    for version in map.values_mut() {
        normalize_json_string(version);
    }
}

fn normalize_dev_engine(value: &mut JsonValue) {
    if let Some(list) = value.as_array_mut() {
        for item in list {
            normalize_dev_engine(item);
        }
    } else if let Some(object) = value.as_object_mut()
        && let Some(version) = object.get_mut("version")
    {
        normalize_json_string(version);
    }
}

fn normalize_json_string(value: &mut JsonValue) {
    if let Some(version) = value.as_str()
        && let Some(normalized) = normalize_comparator_whitespace(version)
    {
        *value = JsonValue::String(normalized);
    }
}

fn normalize_comparator_whitespace(value: &str) -> Option<String> {
    let mut normalized = String::with_capacity(value.len());
    let mut chars = value.char_indices().peekable();
    let mut last_end = 0;
    let mut changed = false;

    while let Some((index, ch)) = chars.next() {
        if !matches!(ch, '>' | '<' | '=') {
            continue;
        }

        normalized.push_str(&value[last_end..index]);
        normalized.push(ch);

        let mut operator_end = index + ch.len_utf8();

        if matches!(ch, '>' | '<')
            && let Some(&(next_index, '=')) = chars.peek()
        {
            chars.next();
            normalized.push('=');
            operator_end = next_index + '='.len_utf8();
        }

        let mut whitespace_end = operator_end;
        let mut saw_whitespace = false;
        let mut probe = chars.clone();

        while let Some(&(next_index, next_ch)) = probe.peek() {
            if !next_ch.is_whitespace() {
                break;
            }

            saw_whitespace = true;
            whitespace_end = next_index + next_ch.len_utf8();
            probe.next();
        }

        if saw_whitespace
            && let Some(&(_, next_ch)) = probe.peek()
            && (next_ch.is_ascii_digit() || matches!(next_ch, 'v' | 'V'))
        {
            while let Some(&(next_index, _)) = chars.peek() {
                if next_index >= whitespace_end {
                    break;
                }

                chars.next();
            }

            last_end = whitespace_end;
            changed = true;
        } else {
            last_end = operator_end;
        }
    }

    if changed {
        normalized.push_str(&value[last_end..]);

        Some(normalized)
    } else {
        None
    }
}

pub fn extract_dev_engine_runtime_version(package_json: &PackageJson, key: &str) -> Option<String> {
    if let Some(engines) = &package_json.dev_engines
        && let Some(engine) = &engines.runtime
    {
        for item in engine.list() {
            if item.name == key
                && let Some(protocol) = &item.version
                && let Some(version) = extract_valid_version_protocol(protocol)
            {
                return Some(version);
            }
        }
    }

    None
}

pub fn extract_dev_engine_package_manager_version(
    package_json: &PackageJson,
    key: &str,
) -> Option<String> {
    if let Some(engines) = &package_json.dev_engines
        && let Some(engine) = &engines.package_manager
    {
        for item in engine.list() {
            if item.name == key
                && let Some(protocol) = &item.version
                && let Some(version) = extract_valid_version_protocol(protocol)
            {
                return Some(version);
            }
        }
    }

    None
}

pub fn extract_engine_version(package_json: &PackageJson, key: &str) -> Option<String> {
    if let Some(engines) = &package_json.engines {
        return engines.get(key).and_then(extract_valid_version_protocol);
    }

    None
}

pub fn extract_package_manager_version<'a>(
    package_json: &'a PackageJson,
    key: &str,
) -> Option<&'a str> {
    if let Some(pm) = &package_json.package_manager {
        let mut parts = pm.split('@');
        let name = parts.next().unwrap_or_default();

        if name == key {
            let value = if let Some(value) = parts.next() {
                // Remove corepack build metadata hash
                if let Some(index) = value.find('+') {
                    &value[0..index]
                } else {
                    value
                }
            } else {
                "latest"
            };

            return Some(value);
        }
    }

    None
}

pub fn extract_volta_version(
    package_json: &PackageJson,
    package_path: &VirtualPath,
    key: &str,
) -> AnyResult<Option<String>> {
    if let Some(volta) = package_json.other_fields.get("volta") {
        if let Some(json::JsonValue::String(inner)) = volta.get(key) {
            return Ok(Some(inner.into()));
        }

        if let Some(json::JsonValue::String(extends_from)) = volta.get("extends") {
            let extends_path = package_path.parent().unwrap().join(extends_from);

            if extends_path.exists() && extends_path.is_file() {
                let content = fs::read_file(&extends_path)?;

                if let Some(other_package_json) = parse_package_json(&content) {
                    return extract_volta_version(&other_package_json, &extends_path, key);
                }
            }
        }
    }

    Ok(None)
}

pub fn insert_dev_engine_version(
    package_json: &mut JsonValue,
    kind: String,
    name: String,
    version: String,
) -> AnyResult<()> {
    if let Some(root) = package_json.as_object_mut() {
        if root.get("devEngines").is_none_or(|node| !node.is_object()) {
            root.insert("devEngines".into(), JsonValue::Object(JsonMap::default()));
        }

        if let Some(JsonValue::Object(dev_engines)) = root.get_mut("devEngines") {
            if dev_engines.get(&kind).is_none_or(|node| !node.is_object()) {
                dev_engines.insert(kind.clone(), JsonValue::Object(JsonMap::default()));
            }

            let mut convert_to_list = false;
            let mut new_list = vec![];

            if let Some(runtime_or_pm) = dev_engines.get_mut(&kind) {
                match runtime_or_pm {
                    JsonValue::Array(list) => {
                        let mut inserted = false;

                        for item in list.iter_mut() {
                            if let Some(object) = item.as_object_mut()
                                && object
                                    .get("name")
                                    .and_then(|n| n.as_str())
                                    .is_some_and(|n| n == name)
                            {
                                object.insert("version".into(), JsonValue::String(version.clone()));
                                inserted = true;
                                break;
                            }
                        }

                        if !inserted {
                            list.push(JsonValue::Object(JsonMap::from_iter([
                                ("name".to_owned(), JsonValue::String(name)),
                                ("version".to_owned(), JsonValue::String(version)),
                            ])));
                        }
                    }
                    JsonValue::Object(object) => {
                        if object.is_empty() {
                            object.insert("name".into(), JsonValue::String(name));
                            object.insert("version".into(), JsonValue::String(version));
                        } else if object
                            .get("name")
                            .and_then(|n| n.as_str())
                            .is_some_and(|n| n == name)
                        {
                            object.insert("version".into(), JsonValue::String(version));
                        } else {
                            convert_to_list = true;

                            new_list.push(JsonValue::Object(object.to_owned()));
                            new_list.push(JsonValue::Object(JsonMap::from_iter([
                                ("name".to_owned(), JsonValue::String(name)),
                                ("version".to_owned(), JsonValue::String(version)),
                            ])));
                        }
                    }
                    _ => {}
                };
            }

            if convert_to_list {
                dev_engines.insert(kind, JsonValue::Array(new_list));
            }
        }
    }

    Ok(())
}

pub fn remove_dev_engine(
    package_json: &mut JsonValue,
    kind: String,
    name: String,
) -> AnyResult<Option<String>> {
    let mut removed_version = None;

    if let Some(root) = package_json.as_object_mut()
        && let Some(JsonValue::Object(dev_engines)) = root.get_mut("devEngines")
    {
        let mut remove_kind = false;

        if let Some(runtime_or_pm) = dev_engines.get_mut(&kind) {
            match runtime_or_pm {
                JsonValue::Array(list) => {
                    list.retain_mut(|item| {
                        if let Some(object) = item.as_object_mut()
                            && object
                                .get("name")
                                .and_then(|n| n.as_str())
                                .is_some_and(|n| n == name)
                        {
                            removed_version = object.remove("version").and_then(|version| {
                                version.as_str().map(|version| version.to_owned())
                            });
                            false
                        } else {
                            true
                        }
                    });
                    remove_kind = list.is_empty();
                }
                JsonValue::Object(object)
                    if object
                        .get("name")
                        .and_then(|n| n.as_str())
                        .is_some_and(|n| n == name) =>
                {
                    remove_kind = true;
                    removed_version = object
                        .remove("version")
                        .and_then(|version| version.as_str().map(|version| version.to_owned()));
                }

                _ => {}
            };
        }

        if remove_kind {
            dev_engines.remove(&kind);
        }
    }

    Ok(removed_version)
}
