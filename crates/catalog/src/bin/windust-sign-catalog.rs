use std::env;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use chrono::Utc;
use ed25519_dalek::SigningKey;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use windust_catalog::{
    Catalog, CatalogSignature, EMBEDDED_CATALOG_KEY_ID, TrustedPublicKey, sign_catalog_bytes,
    verify_catalog_signature,
};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::FAILURE
        }
    }
}

fn print_usage() {
    println!(
        "\
windust-sign-catalog — Ed25519 signing helper for WinDust catalog.toml

USAGE:
  windust-sign-catalog keygen [--out-key <path>] [--out-pub <path>] [--key-id <id>] [--force]
  windust-sign-catalog sign --catalog <path> --key <path> --key-id <id> --out <sig_path>
  windust-sign-catalog verify --catalog <path> --sig <sig_path> --pubkey <b64> [--key-id <id>]

COMMANDS:
  keygen    Generate a fresh 256-bit Ed25519 keypair (Base64 encoded).
            Store the private key offline and NEVER commit it to Git.
  sign      Validate catalog.toml strictly, sign its exact raw bytes, and write catalog.toml.sig.
  verify    Strictly verify catalog.toml.sig (Ed25519 verify_strict) and validate catalog.toml."
    );
}

fn run() -> Result<(), String> {
    let mut args = env::args().skip(1);
    let Some(cmd) = args.next() else {
        print_usage();
        return Err("missing subcommand (expected 'keygen', 'sign', or 'verify')".to_owned());
    };

    let rest: Vec<String> = args.collect();
    match cmd.as_str() {
        "-h" | "--help" | "help" => {
            print_usage();
            Ok(())
        }
        "keygen" => cmd_keygen(&rest),
        "sign" => cmd_sign(&rest),
        "verify" => cmd_verify(&rest),
        other => Err(format!(
            "unknown subcommand '{other}' (expected 'keygen', 'sign', or 'verify')"
        )),
    }
}

fn take_opt(args: &[String], flag: &str) -> Result<Option<String>, String> {
    let mut i = 0;
    let mut found: Option<String> = None;
    while i < args.len() {
        if args[i] == flag {
            let val = args
                .get(i + 1)
                .ok_or_else(|| format!("flag '{flag}' requires a value"))?;
            if found.is_some() {
                return Err(format!("flag '{flag}' specified more than once"));
            }
            found = Some(val.clone());
            i += 2;
        } else {
            i += 1;
        }
    }
    Ok(found)
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|arg| arg == flag)
}

fn validate_known_flags(
    args: &[String],
    value_flags: &[&str],
    bool_flags: &[&str],
) -> Result<(), String> {
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if value_flags.contains(&arg) {
            if i + 1 >= args.len() {
                return Err(format!("flag '{arg}' requires a value"));
            }
            i += 2;
        } else if bool_flags.contains(&arg) {
            i += 1;
        } else {
            return Err(format!("unexpected argument '{arg}'"));
        }
    }
    Ok(())
}

/// Generates a 32-byte cryptographically random Ed25519 seed using OS CSPRNG entropy via `uuid` v4
/// (3 x 122 = 366 random bits condensed with SHA-256 to a uniform 256-bit seed).
fn generate_ed25519_signing_key() -> SigningKey {
    let mut hasher = Sha256::new();
    hasher.update(Uuid::new_v4().as_bytes());
    hasher.update(Uuid::new_v4().as_bytes());
    hasher.update(Uuid::new_v4().as_bytes());
    let seed: [u8; 32] = hasher.finalize().into();
    SigningKey::from_bytes(&seed)
}

fn write_file_checked(path: &Path, content: &str, force: bool) -> Result<(), String> {
    if path.exists() && !force {
        return Err(format!(
            "refusing to overwrite existing file '{}' (pass --force to overwrite)",
            path.display()
        ));
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|err| format!("failed to create directory '{}': {err}", parent.display()))?;
    }
    let mut file = File::create(path)
        .map_err(|err| format!("failed to create '{}': {err}", path.display()))?;
    file.write_all(content.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|err| format!("failed to write '{}': {err}", path.display()))
}

fn cmd_keygen(args: &[String]) -> Result<(), String> {
    if has_flag(args, "-h") || has_flag(args, "--help") {
        print_usage();
        return Ok(());
    }
    validate_known_flags(
        args,
        &["--out-key", "--out-pub", "--key-id"],
        &["--force", "-h", "--help"],
    )?;

    let out_key = take_opt(args, "--out-key")?.map(PathBuf::from);
    let out_pub = take_opt(args, "--out-pub")?.map(PathBuf::from);
    let key_id = take_opt(args, "--key-id")?.unwrap_or_else(|| EMBEDDED_CATALOG_KEY_ID.to_owned());
    let force = has_flag(args, "--force");

    let signing_key = generate_ed25519_signing_key();
    let verifying_key = signing_key.verifying_key();

    let secret_b64 = BASE64_STANDARD.encode(signing_key.to_bytes());
    let public_b64 = BASE64_STANDARD.encode(verifying_key.to_bytes());

    if let Some(key_path) = &out_key {
        write_file_checked(key_path, &format!("{secret_b64}\n"), force)?;
        println!("Private signing key written to: {}", key_path.display());
        println!("WARNING: Keep this private key offline and NEVER commit it to Git.");
    } else {
        println!("private_key_base64 = \"{secret_b64}\"");
        println!("WARNING: Store this private key offline and NEVER commit it to Git.");
    }

    if let Some(pub_path) = &out_pub {
        write_file_checked(pub_path, &format!("{public_b64}\n"), force)?;
        println!("Public verifying key written to: {}", pub_path.display());
    }

    println!("key_id = \"{key_id}\"");
    println!("public_key_base64 = \"{public_b64}\"");
    Ok(())
}

fn load_signing_key(path: &Path) -> Result<SigningKey, String> {
    let raw_text = fs::read_to_string(path)
        .map_err(|err| format!("failed to read private key '{}': {err}", path.display()))?;
    let trimmed = raw_text.trim();
    let decoded = BASE64_STANDARD
        .decode(trimmed)
        .map_err(|err| format!("invalid Base64 private key in '{}': {err}", path.display()))?;
    let seed: [u8; 32] = decoded.try_into().map_err(|v: Vec<u8>| {
        format!(
            "invalid Ed25519 private key length in '{}': expected 32 bytes, got {}",
            path.display(),
            v.len()
        )
    })?;
    Ok(SigningKey::from_bytes(&seed))
}

fn cmd_sign(args: &[String]) -> Result<(), String> {
    if has_flag(args, "-h") || has_flag(args, "--help") {
        print_usage();
        return Ok(());
    }
    validate_known_flags(
        args,
        &["--catalog", "--key", "--key-id", "--out"],
        &["-h", "--help"],
    )?;

    let catalog_path = PathBuf::from(
        take_opt(args, "--catalog")?.ok_or_else(|| "sign requires --catalog <path>".to_owned())?,
    );
    let key_path = PathBuf::from(
        take_opt(args, "--key")?.ok_or_else(|| "sign requires --key <path>".to_owned())?,
    );
    let key_id =
        take_opt(args, "--key-id")?.ok_or_else(|| "sign requires --key-id <id>".to_owned())?;
    let out_path = PathBuf::from(
        take_opt(args, "--out")?.ok_or_else(|| "sign requires --out <sig_path>".to_owned())?,
    );

    if key_id.trim().is_empty() {
        return Err("--key-id must not be empty".to_owned());
    }

    let raw_catalog_bytes = fs::read(&catalog_path)
        .map_err(|err| format!("failed to read catalog '{}': {err}", catalog_path.display()))?;
    let catalog_str = std::str::from_utf8(&raw_catalog_bytes).map_err(|err| {
        format!(
            "catalog '{}' is not valid UTF-8: {err}",
            catalog_path.display()
        )
    })?;

    // Strictly validate catalog before signing so broken catalogs are never signed.
    let catalog = Catalog::load_from_str(catalog_str)
        .map_err(|err| format!("catalog failed strict validation before signing: {err}"))?;

    let signing_key = load_signing_key(&key_path)?;
    let sig = sign_catalog_bytes(&raw_catalog_bytes, &signing_key, &key_id);
    let toml_sig = sig
        .to_toml_string()
        .map_err(|err| format!("failed to serialize signature envelope: {err}"))?;

    write_file_checked(&out_path, &toml_sig, true)?;

    let pub_b64 = BASE64_STANDARD.encode(signing_key.verifying_key().to_bytes());
    println!(
        "Signed {} ({} apps, {} profiles, {} bytes)",
        catalog_path.display(),
        catalog.apps.len(),
        catalog.profiles.len(),
        raw_catalog_bytes.len()
    );
    println!("  key_id:    {key_id}");
    println!("  signed_at: {}", sig.signed_at.to_rfc3339());
    println!("  pubkey:    {pub_b64}");
    println!("  output:    {}", out_path.display());
    Ok(())
}

fn cmd_verify(args: &[String]) -> Result<(), String> {
    if has_flag(args, "-h") || has_flag(args, "--help") {
        print_usage();
        return Ok(());
    }
    validate_known_flags(
        args,
        &["--catalog", "--sig", "--pubkey", "--key-id"],
        &["-h", "--help"],
    )?;

    let catalog_path = PathBuf::from(
        take_opt(args, "--catalog")?
            .ok_or_else(|| "verify requires --catalog <path>".to_owned())?,
    );
    let sig_path = PathBuf::from(
        take_opt(args, "--sig")?.ok_or_else(|| "verify requires --sig <sig_path>".to_owned())?,
    );
    let pubkey_b64 = take_opt(args, "--pubkey")?
        .ok_or_else(|| "verify requires --pubkey <base64>".to_owned())?;
    let expected_key_id = take_opt(args, "--key-id")?;

    let raw_catalog_bytes = fs::read(&catalog_path)
        .map_err(|err| format!("failed to read catalog '{}': {err}", catalog_path.display()))?;
    let sig_toml = fs::read_to_string(&sig_path)
        .map_err(|err| format!("failed to read signature '{}': {err}", sig_path.display()))?;

    let sig = CatalogSignature::from_toml_str(&sig_toml)
        .map_err(|err| format!("failed to parse signature envelope: {err}"))?;

    let trusted_key_id = expected_key_id.unwrap_or_else(|| sig.key_id.clone());
    let trusted = TrustedPublicKey {
        key_id: trusted_key_id,
        public_key_base64: pubkey_b64,
    };

    verify_catalog_signature(&raw_catalog_bytes, &sig, &[trusted], Utc::now())
        .map_err(|err| format!("signature verification failed: {err}"))?;

    let catalog_str = std::str::from_utf8(&raw_catalog_bytes)
        .map_err(|err| format!("catalog is not valid UTF-8: {err}"))?;
    let catalog = Catalog::load_from_str(catalog_str)
        .map_err(|err| format!("catalog failed strict validation: {err}"))?;

    println!(
        "OK: valid Ed25519 signature (key_id='{}', signed_at={}) and valid catalog ({} apps, {} profiles)",
        sig.key_id,
        sig.signed_at.to_rfc3339(),
        catalog.apps.len(),
        catalog.profiles.len()
    );
    Ok(())
}
