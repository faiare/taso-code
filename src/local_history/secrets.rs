//! 鍵やパスワードなど、写しを残してはいけないファイルの判定。

use std::path::Path;

/// 秘密の値だけを入れるディレクトリ。
const DIRS: [&str; 3] = [".aws", ".gnupg", ".ssh"];

const NAMES: [&str; 15] = [
    ".git-credentials",
    ".htpasswd",
    ".netrc",
    ".npmrc",
    ".pgpass",
    ".pypirc",
    "_netrc",
    "auth.json",
    "credentials",
    "credentials.json",
    "id_dsa",
    "id_ecdsa",
    "id_ed25519",
    "id_rsa",
    "secrets",
];

const EXTENSIONS: [&str; 13] = [
    "env", "jks", "kdbx", "key", "keystore", "p12", "p8", "pem", "pfx", "ppk", "tfstate", "tfvars",
    "asc",
];

/// `.env.example` のように、値を入れずにリポジトリに置くもの。
const TEMPLATES: [&str; 4] = ["dist", "example", "sample", "template"];

/// `path` の名前か、置き場所から、秘密のファイルと分かるか。大文字と小文字は区別しない。
pub fn is_secret_path(path: &Path) -> bool {
    let in_secret_dir = path.parent().is_some_and(|parent| {
        parent.components().any(|part| {
            let part = part.as_os_str().to_string_lossy().to_lowercase();
            DIRS.contains(&part.as_str())
        })
    });
    let Some(name) = path.file_name() else {
        return in_secret_dir;
    };
    in_secret_dir || is_secret_name(&name.to_string_lossy().to_lowercase())
}

fn is_secret_name(name: &str) -> bool {
    if NAMES.contains(&name) || name.starts_with("secrets.") {
        return true;
    }
    let extension = name.rsplit_once('.').map(|(_, extension)| extension);
    if name == ".env" || name.starts_with(".env.") {
        return !extension.is_some_and(|extension| TEMPLATES.contains(&extension));
    }
    if extension.is_some_and(|extension| EXTENSIONS.contains(&extension)) {
        return true;
    }
    // `terraform.tfstate.backup` や `prod.auto.tfvars.json` など。
    name.contains(".tfstate.")
        || name.contains(".tfvars.")
        || (extension == Some("json")
            && (name.contains("service-account") || name.contains("service_account")))
}

/// 中身に秘密鍵が書かれているか。
pub fn has_private_key(text: &str) -> bool {
    text.match_indices("-----BEGIN ").any(|(at, begin)| {
        text[at + begin.len()..].lines().next().is_some_and(|rest| {
            rest.split_once("-----")
                .is_some_and(|(label, _)| label.contains("PRIVATE KEY"))
        })
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{has_private_key, is_secret_path};

    #[test]
    fn files_that_hold_secrets_are_found_by_name_and_place() {
        for path in [
            "/p/.env",
            "/p/.env.local",
            "/p/.ENV.Production",
            "/p/prod.env",
            "/p/server.pem",
            "/p/Server.KEY",
            "/p/id_ed25519",
            "/p/.npmrc",
            "/p/auth.json",
            "/p/config/secrets.yml",
            "/p/credentials.json",
            "/p/my-service-account-1.json",
            "/p/terraform.tfstate.backup",
            "/p/prod.auto.tfvars.json",
            "/p/.ssh/config",
            "/p/.aws/nested/file.txt",
        ] {
            assert!(is_secret_path(Path::new(path)), "{path}");
        }
        for path in [
            "/p/.env.example",
            "/p/.env.local.sample",
            "/p/.envrc.md",
            "/p/environment.ts",
            "/p/src/key.rs",
            "/p/src/secrets_view.rs",
            "/p/package.json",
            "/p/id_rsa.pub",
            "/p/ssh/config",
        ] {
            assert!(!is_secret_path(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn private_keys_are_found_in_the_text() {
        // 鍵を探すツールに、このファイルを鍵と間違えさせない。
        let begin = "-----BEGIN";
        assert!(has_private_key(&format!(
            "key = \"\"\"\n{begin} RSA PRIVATE KEY-----\nabc"
        )));
        assert!(has_private_key(&format!("{begin} PRIVATE KEY-----")));
        assert!(!has_private_key(&format!("{begin} CERTIFICATE-----\nabc")));
        assert!(!has_private_key("PRIVATE KEY"));
        assert!(!has_private_key(&format!("{begin} ")));
    }
}
