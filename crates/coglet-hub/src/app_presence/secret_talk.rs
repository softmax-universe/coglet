//! Notices a turn that talks about a password, a PIN, a code or a key.
//!
//! People say one in too many ways to find it and take it out ("it's, um, blue horse"), so a turn
//! that names one is not passed on at all. Being wrong costs the turns after it too, so words that
//! are common in other talk ("pin this tab", "the code is broken") need more than themselves.
use super::turn_log::shaped;

/// Anywhere in the text, because many languages join words or don't part them.
const NAMES: [&str; 22] = [
    "password",
    "passwd",
    "passcode",
    "passphrase",
    "credentials",
    "passwort",
    "kennwort",
    "geheimzahl",
    "wachtwoord",
    "contraseña",
    "contrasena",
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
/// Names of more than one word, as they read without punctuation.
const PHRASES: [&str; 9] = [
    "pass word",
    "pass code",
    "pass phrase",
    "seed phrase",
    "recovery phrase",
    "card number",
    "social security",
    "mot de passe",
    "parola d ordine",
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
    let spaced = format!(" {}", words.join(" "));
    if PHRASES.iter().any(|p| spaced.contains(&format!(" {p}"))) {
        return true;
    }
    let mut code = false;
    for (n, word) in words.iter().enumerate() {
        let before = n.checked_sub(1).map_or("", |b| words[b]);
        let after = words.get(n + 1).copied().unwrap_or_default();
        let given = after == "is" || after == "s" || number(after);
        let owned = matches!(before, "my" | "your" | "his" | "her" | "their" | "our");
        code |= matches!(*word, "code" | "codes" | "pin");
        let named = match *word {
            // "Senha" is also the end of "desenha".
            "otp" | "cvv" | "cvc" | "pins" | "senha" => true,
            // Any words can stand around the noun ("my ATM PIN for cash is ..."), so only the
            // plain request to pin something is let through.
            "pin" => {
                !(matches!(
                    before,
                    "" | "please" | "you" | "to" | "and" | "then" | "also" | "now" | "ll"
                ) && matches!(
                    after,
                    "this" | "that" | "these" | "those" | "it" | "them" | "the"
                ) && !matches!(words.get(n + 2), Some(&("is" | "s"))))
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
            "code" | "codes" => matches!(
                before,
                "access"
                    | "security"
                    | "verification"
                    | "confirmation"
                    | "authentication"
                    | "login"
                    | "recovery"
                    | "backup"
                    | "door"
                    | "time"
                    | "factor"
            ),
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
/// that something else goes by, such as a pull request or a year, is no code.
fn has_code(words: &[&str]) -> bool {
    let (mut run, mut other) = (0, false);
    for (n, word) in words.iter().enumerate() {
        if !word.chars().all(|c| c.is_ascii_digit()) {
            run = 0;
            continue;
        }
        if run == 0 {
            let before = n.checked_sub(1).map_or("", |b| words[b]);
            other = match before {
                "pr" | "prs" | "request" | "issue" | "line" | "port" | "error" => true,
                "in" | "from" | "since" => word.len() == 4 && ("1900".."2100").contains(word),
                _ => false,
            };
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
            "My ATM PIN for cash withdrawals is 4412.",
            "My ATM PIN for cash withdrawals is four four one two.",
            "PIN for the gym locker: 4412",
            "the gym locker pin, it is four four one two",
            "PIN, it's four four one two",
            "PIN, that is, 4412",
            "the PINs are 4412 and 9911",
            "the pin, um, four four one two",
            "one time code 482913",
            "The door code is 4 4 1 2",
            "the code for the door, 4412",
            "the door code, um, four four one two",
            "the access code, um, A7K9Q2",
            "the backup codes, a1b2-c3d4 e5f6-g7h8",
            "the code came in 482913",
            "the pass-word, it's blue",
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
            "can you pin it to the top",
            "who is my secret santa",
            "keep it a secret from Ana",
            "the code is broken, open the tests",
            "my code is a mess",
            "review the code in PR 1582",
            "review the code from 2026",
            "bypass code review",
            "the scorecard number is off",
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
