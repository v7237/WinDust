use std::fs;
use std::path::Path;

use crate::schema::{Catalog, CatalogError, SCHEMA_VERSION, UserProfileFile};
use crate::validator::validate_user_profile;

/// Loads and validates a user `profile.toml` from disk against the active [`Catalog`].
pub fn load_user_profile(path: &Path, catalog: &Catalog) -> Result<UserProfileFile, CatalogError> {
    let raw = fs::read_to_string(path)?;
    load_user_profile_from_str(&raw, catalog)
}

/// Parses and validates a user `profile.toml` string against the active [`Catalog`].
pub fn load_user_profile_from_str(
    contents: &str,
    catalog: &Catalog,
) -> Result<UserProfileFile, CatalogError> {
    let profile: UserProfileFile = toml::from_str(contents)?;
    validate_user_profile(&profile, catalog)?;
    Ok(profile)
}

/// Validates and writes a [`UserProfileFile`] as pretty-formatted TOML to `path`.
pub fn save_user_profile(
    path: &Path,
    profile: &UserProfileFile,
    catalog: &Catalog,
) -> Result<(), CatalogError> {
    validate_user_profile(profile, catalog)?;
    let serialized = toml::to_string_pretty(profile)?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, serialized)?;
    Ok(())
}

/// Constructs a [`UserProfileFile`] snapshot from one of the catalog's built-in profiles.
pub fn user_profile_from_builtin(
    catalog: &Catalog,
    profile_id: &str,
) -> Result<UserProfileFile, CatalogError> {
    let def = catalog
        .find_profile(profile_id)
        .ok_or_else(|| CatalogError::Validation(format!("unknown profile '{profile_id}'")))?;

    let profile = UserProfileFile {
        schema_version: SCHEMA_VERSION,
        name: def.name.clone(),
        base_profile: Some(def.id.clone()),
        apps: def.apps.clone(),
        tweaks: def.tweaks.clone(),
        optimizations: def.optimizations.clone(),
        ifeo_taskmgr_app: def.ifeo_taskmgr_app.clone(),
    };

    validate_user_profile(&profile, catalog)?;
    Ok(profile)
}
