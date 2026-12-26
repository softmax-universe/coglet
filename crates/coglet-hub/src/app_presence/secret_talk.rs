//! Notices a turn that talks about a password, a PIN, a code or a key.
//!
//! People say one in too many ways to find it and take it out ("it's, um, blue horse"), so a turn
//! that names one is not passed on at all. Being wrong costs the turns after it too, so words that
//! are common in other talk ("pin this tab", "the code is broken") need more than themselves.
use super::turn_log::shaped;

/// Anywhere in the text, because many languages join words or don't part them.
const NAMES: [&str; 31] = [
    "password",
    "pass word",
    "passwd",
    "passcode",
    "pass code",
    "passphrase",
    "pass phrase",
    "seed phrase",
    "recovery phrase",
    "credentials",
    "card number",
    "social security",
    "passwort",
    "kennwort",
    "geheimzahl",
    "wachtwoord",
    "contraseña",
    "contrasena",
    "mot de passe",
    "parola d'ordine",
    "lösenord",
    "adgangskode",
    "passord",
    "hasło",
    "şifre",
    "парол",
    "密码",
    "密碼",
    "パスワード",
    "暗証番号",
    "비밀번호",
];

/// Whether what was said and its answer, taken together, name a secret.
pub(super) fn names_secret(said: &str, answer: &str) -> bool {
    let text = format!("{said}\n{answer}").to_lowercase();
    if NAMES.iter().any(|name| text.contains(name)) {
        return true;
    }
    let key = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_');
    let mut raw = said.split(|c| !key(c)).chain(answer.split(|c| !key(c)));
    if raw.any(shaped) {
        return true;
    }
    let words: Vec<&str> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let mut code = false;
    for (n, word) in words.iter().enumerate() {
        let before = n.checked_sub(1).map_or("", |b| words[b]);
        let after = words.get(n + 1).copied().unwrap_or_default();
        let given = after == "is" || after == "s" || number(after);
        let owned = matches!(before, "my" | "your" | "his" | "her" | "their" | "our");
        code |= matches!(*word, "code" | "codes");
        let named = match *word {
            // "Senha" is also the end of "desenha".
            "otp" | "cvv" | "cvc" | "pins" | "senha" => true,
            "pin" => {
                owned
                    || given
                    || matches!(
                        before,
                        "the" | "a" | "new" | "old" | "bank" | "card" | "phone"
                    )
                    || matches!(after, "code" | "number")
            }
            "key" | "keys" => matches!(
                before,
                "api"
                    | "private"
                    | "secret"
                    | "recovery"
                    | "ssh"
                    | "wifi"
                    | "license"
                    | "encryption"
            ),
            "token" | "secret" => {
                owned
                    || given
                    || matches!(
                        before,
                        "access" | "auth" | "api" | "bearer" | "client" | "github"
                    )
            }
            "social" => owned && given,
            _ => false,
        };
        // "My secret santa" is no secret of this kind.
        if named && !(*word == "secret" && after == "santa") {
            return true;
        }
    }
    code && has_code(&words)
}

fn number(word: &str) -> bool {
    word.starts_with(|c: char| c.is_ascii_digit())
}

/// Whether there are four digits or more in a row, also when they are said one by one. A number
/// that something else goes by, such as a pull request, is no code.
fn has_code(words: &[&str]) -> bool {
    let (mut run, mut other) = (0, false);
    for (n, word) in words.iter().enumerate() {
        if !word.chars().all(|c| c.is_ascii_digit()) {
            run = 0;
            continue;
        }
        if run == 0 {
            other = n > 0
                && matches!(
                    words[n - 1],
                    "pr" | "request" | "issue" | "line" | "port" | "error" | "in"
                );
        }
        run += word.len();
        if run >= 4 && !other {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn talk_of_a_secret_is_noticed_however_it_is_said() {
        for text in [
            "My password is, uh, hunter2",
            "the wifi pass word, it's blue horse",
            "open the password settings",
            "mein Passwort ist hunter2",
            "mi contraseña es hunter2",
            "mon mot de passe est hunter2",
            "мой пароль hunter2",
            "パスワードはhunter2です",
            "minha senha é hunter2",
            "my API key, um, abcd",
            "my PIN's 4412",
            "the PINs are 4412 and 9911",
            "the pin, um, four four one two",
            "one time code 482913",
            "The door code is 4 4 1 2",
            "the code for the door, 4412",
            "my credentials are ann and blue",
            "my token is abc",
            "my social is 123 45 6789",
            "use sk-proj-abcdefghijklmnop",
        ] {
            assert!(names_secret(text, ""), "{text}");
            assert!(names_secret("Go on", text), "{text}");
        }
        assert!(names_secret("What's the code in my texts?", "It's 482913."));
    }

    #[test]
    fn everyday_talk_is_not_a_secret() {
        for text in [
            "pin this tab",
            "pin that card please",
            "who is my secret santa",
            "keep it a secret from Ana",
            "the code is broken, open the tests",
            "my code is a mess",
            "review the code in PR 1582",
            "the cookie is stale",
            "open Claude Code",
            "how many tokens was that",
            "ask my secretary about the pinned tab",
            "remind me at 4:15",
        ] {
            assert!(!names_secret(text, "Done."), "{text}");
        }
    }
}
