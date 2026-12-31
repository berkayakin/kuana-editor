//! Files that usually hold passwords or keys, by their names. Extensions
//! never hear of an agent's changes to them (`agent-edited`,
//! `agent-finished`): not their text, nor that they changed.

use std::path::Path;

/// Programs. `SecretService.cs` is about secrets; `secrets.json` holds them.
const CODE: [&str; 38] = [
    "bas", "c", "cc", "cpp", "cs", "cshtml", "css", "dart", "ex", "fs", "go", "h", "hpp", "html", "java", "js", "jsx", "kt", "less", "lua", "m", "mjs", "php", "pl", "py", "r", "razor", "rb", "rs", "sass", "scala", "scss",
    "sql", "svelte", "swift", "ts", "tsx", "vue",
];
/// Keys, certificates and settings with passwords in them.
const EXTENSIONS: [&str; 26] = [
    "asc", "cer", "crt", "csr", "der", "env", "envrc", "gpg", "jks", "kdb", "kdbx", "key", "keystore", "keytab", "mobileprovision", "ovpn", "p12", "p7b", "p8", "pem", "pfx", "pgpass", "ppk", "publishsettings", "snk", "tfstate",
];
const NAMES: [&str; 12] = [".dockercfg", ".dockerconfigjson", ".git-credentials", ".htpasswd", ".my.cnf", ".netrc", ".npmrc", ".pypirc", ".s3cfg", ".vault-token", "_netrc", "kubeconfig"];
/// SSH keys, `id_rsa.pub` too.
const KEYS: [&str; 5] = ["id_dsa", "id_ecdsa", "id_ed25519", "id_rsa", "id_xmss"];
/// Folders where programs keep the user's own keys.
const FOLDERS: [&str; 7] = [".aws", ".azure", ".docker", ".gnupg", ".kube", ".ssh", "usersecrets"];
/// What a copy of a file ends with.
const COPIES: [&str; 8] = ["~", ".bak", ".backup", ".old", ".orig", ".save", ".swp", ".tmp"];

/// Whether `path` is such a file: `.env`, `server.key`, `id_rsa`,
/// `secrets.json`, a copy of one, or anything in `.ssh`.
pub fn is_private(path: &Path) -> bool {
    let path = path.to_string_lossy().to_lowercase();
    let mut parts = path.rsplit(['/', '\\']);
    // Windows drops dots and spaces at a name's end.
    let ended = ['.', ' '];
    let mut name = parts.next().unwrap_or_default().trim_end_matches(ended);
    while let Some(copied) = COPIES.iter().find_map(|end| name.strip_suffix(end)) {
        name = copied.trim_end_matches(ended);
    }
    let extension = name.rsplit_once('.').map_or("", |(_, e)| e);
    let stem = name.trim_start_matches('.').split('.').next().unwrap_or_default();
    let code = CODE.contains(&extension);
    let secret = |text: &str| text.contains("secret") || text.contains("credential");
    let named = if code { matches!(stem, "secret" | "secrets" | "credential" | "credentials") } else { secret(name) };
    name.starts_with(".env")
        || EXTENSIONS.contains(&extension)
        || name.contains(".tfvars")
        || NAMES.contains(&name)
        || KEYS.iter().any(|key| name.starts_with(key))
        || named
        || parts.any(|folder| FOLDERS.contains(&folder) || !code && secret(folder))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_with_keys_are_private() {
        for path in [
            ".env", ".ENV", "C:\\shop\\.env.local", "C:\\Shop\\.Env.Production", "app/.env.example", "prod.env", ".env.bak", "certs/server.pem", "certs\\SERVER.PEM", "server.key", "server.key.old", "server.key.", ".env. ", ".env..bak", "server.key..bak", "site.pfx", "a.p12", "id_rsa", "ID_RSA",
            "id_ed25519.pub", "/home/a/.ssh/config", "C:\\Users\\a\\.SSH\\known_hosts", "secrets.json", "C:/Users/a/AppData/Roaming/Microsoft/UserSecrets/0f/secrets.json", "client_secret_12.json", "db-credentials.yml", ".aws/credentials",
            "config/credentials.yml.enc", "secrets.py", "k8s/secrets/db.yaml", "docker/secrets/db_password", ".npmrc", "terraform.tfstate", "prod.auto.tfvars", ".kube/config",
        ] {
            assert!(is_private(Path::new(path)), "{path}");
        }
        for path in [
            "src/Order.cs", "C:\\shop\\src\\Order.cs", "appsettings.json", "SecretService.cs", "src/Secrets/Vault.cs", "environment.ts", "keyboard.rs", "Key.cs", "TokenHandler.go", "docker-compose.yml", "README.md", "Dockerfile",
        ] {
            assert!(!is_private(Path::new(path)), "{path}");
        }
    }
}
