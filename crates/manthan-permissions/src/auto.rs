//! The built-in "always ask" list of auto mode (and of `sandbox.autoAllowBashIfSandboxed`):
//! commands that reach outside the machine or destroy work, which the OS sandbox does not
//! make safe. They still ask in auto mode; everything else that stays inside the project runs
//! in the sandbox without asking.

use crate::rule::{CommandPattern, Match};
use crate::shell::Word;

/// Outward-facing or destructive commands, in rule syntax (matched like deny rules: program by
/// base name, flags as a set, words in order).
const ALWAYS_ASK: &[&str] = &[
    // Version control that changes shared or committed history.
    "git push:*",
    "git reset --hard:*",
    "git clean -f:*",
    "git branch -D:*",
    "git tag -d:*",
    "git filter-branch:*",
    // Package publishing.
    "npm publish:*",
    "npm unpublish:*",
    "pnpm publish:*",
    "yarn publish:*",
    "yarn npm publish:*",
    "bun publish:*",
    "cargo publish:*",
    "cargo yank:*",
    "twine upload:*",
    "poetry publish:*",
    "uv publish:*",
    "gem push:*",
    "dotnet nuget push:*",
    "mvn deploy:*",
    "gradle publish:*",
    "./gradlew publish:*",
    "pod trunk push:*",
    // Containers, clusters and infrastructure.
    "docker push:*",
    "docker login:*",
    "podman push:*",
    "kubectl apply:*",
    "kubectl delete:*",
    "kubectl create:*",
    "kubectl replace:*",
    "kubectl patch:*",
    "kubectl scale:*",
    "kubectl rollout:*",
    "kubectl exec:*",
    "helm install:*",
    "helm upgrade:*",
    "helm uninstall:*",
    "helm delete:*",
    "terraform apply:*",
    "terraform destroy:*",
    "tofu apply:*",
    "tofu destroy:*",
    "pulumi up:*",
    "pulumi destroy:*",
    // Deploy tools.
    "fly deploy:*",
    "flyctl deploy:*",
    "vercel:*",
    "netlify deploy:*",
    "firebase deploy:*",
    "wrangler deploy:*",
    "wrangler publish:*",
    "heroku:*",
    "aws:*",
    "gcloud:*",
    "az:*",
    // Hosted git.
    "gh pr create:*",
    "gh pr merge:*",
    "gh pr close:*",
    "gh pr comment:*",
    "gh pr review:*",
    "gh issue create:*",
    "gh issue comment:*",
    "gh release create:*",
    "gh repo create:*",
    "gh repo delete:*",
    "gh api:*",
    "glab mr create:*",
    "glab mr merge:*",
    // Other machines.
    "ssh:*",
    "scp:*",
    "sftp:*",
    "rsync:*",
    "telnet:*",
    "nc:*",
    "ncat:*",
    // Mail.
    "mail:*",
    "mailx:*",
    "sendmail:*",
    "mutt:*",
    "msmtp:*",
];

/// Why `words` (one form of a sub-command) is on the always-ask list, or `None`. A word that is
/// only known when the command runs and could complete a match also asks.
pub(crate) fn always_ask(words: &[Word]) -> Option<String> {
    for spec in ALWAYS_ASK {
        let Ok(p) = CommandPattern::parse(spec.trim_end_matches(":*").trim_end()) else {
            continue;
        };
        let p = CommandPattern { prefix: true, ..p };
        match p.denies(words) {
            Match::Yes => {
                return Some(format!(
                    "`{}` is outward-facing or destructive, so auto mode asks",
                    spec.trim_end_matches(":*")
                ));
            }
            Match::Maybe => {
                return Some(format!(
                    "it might run `{}` (some words are only known when it runs), so auto mode asks",
                    spec.trim_end_matches(":*")
                ));
            }
            Match::No => {}
        }
    }
    http_write(words)
}

/// `curl` and `wget` that send data or use a method other than GET and HEAD.
fn http_write(words: &[Word]) -> Option<String> {
    let name = words.first()?;
    let prog = match name {
        Word::Lit(n) => crate::commands::program_name(n),
        _ => return None,
    };
    if prog != "curl" && prog != "wget" {
        return None;
    }
    let says = || {
        Some(format!(
            "`{prog}` sends data to a server, so auto mode asks"
        ))
    };
    let mut args = words[1..].iter().peekable();
    while let Some(w) = args.next() {
        let Some(a) = w.lit() else {
            // An unknown word could be `-X POST` or `--data`.
            return says();
        };
        let method = |m: &str| {
            let m = m.trim().to_ascii_uppercase();
            !m.is_empty() && m != "GET" && m != "HEAD"
        };
        if prog == "curl" {
            if let Some(m) = a.strip_prefix("-X").filter(|m| !m.is_empty()) {
                if method(m) {
                    return says();
                }
                continue;
            }
            if let Some(m) = a.strip_prefix("--request=") {
                if method(m) {
                    return says();
                }
                continue;
            }
            if a == "-X" || a == "--request" {
                match args.next().map(Word::lit) {
                    Some(Some(m)) if !method(m) => continue,
                    _ => return says(),
                }
            }
            let data = [
                "-d",
                "--data",
                "--data-raw",
                "--data-binary",
                "--data-urlencode",
                "--json",
                "-F",
                "--form",
                "--form-string",
                "-T",
                "--upload-file",
            ];
            let flag = a.split_once('=').map_or(a, |(f, _)| f);
            if data.contains(&flag)
                || (a.starts_with("-d") && a.len() > 2)
                || (a.starts_with("-F") && a.len() > 2)
                || (a.starts_with("-T") && a.len() > 2)
            {
                return says();
            }
        } else {
            let flag = a.split_once('=').map_or(a, |(f, _)| f);
            if ["--post-data", "--post-file", "--body-data", "--body-file"].contains(&flag) {
                return says();
            }
            if flag == "--method" {
                let m = match a.split_once('=') {
                    Some((_, m)) => Some(m),
                    None => args.next().and_then(Word::lit),
                };
                if m.is_none_or(method) {
                    return says();
                }
            }
        }
    }
    None
}

/// `rm` with `-r`/`-R`/`--recursive`: the literal targets (the caller checks they are all in a
/// temporary directory). `None` when not a recursive `rm`.
pub(crate) fn recursive_rm_targets(words: &[Word]) -> Option<Vec<&Word>> {
    let name = words.first()?.lit()?;
    if crate::commands::program_name(name) != "rm" {
        return None;
    }
    let mut recursive = false;
    let mut targets = Vec::new();
    let mut end = false;
    for w in &words[1..] {
        match w.lit() {
            Some("--") if !end => end = true,
            Some(a) if !end && a.starts_with("--") => {
                recursive |= a == "--recursive";
            }
            Some(a) if !end && a.starts_with('-') && a.len() > 1 => {
                recursive |= a.contains('r') || a.contains('R');
            }
            _ => targets.push(w),
        }
    }
    recursive.then_some(targets)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rule::split_words;

    fn lit(s: &str) -> Vec<Word> {
        split_words(s).unwrap().into_iter().map(Word::Lit).collect()
    }

    #[test]
    fn the_list_parses() {
        for spec in ALWAYS_ASK {
            assert!(spec.ends_with(":*"), "{spec}");
            assert!(
                CommandPattern::parse(spec.trim_end_matches(":*")).is_ok(),
                "{spec}"
            );
        }
    }

    #[test]
    fn outward_commands_ask_and_local_ones_do_not() {
        let asks = [
            "git push",
            "git push origin main --force",
            "git -C sub push",
            "/usr/bin/git push",
            "git reset --hard HEAD~1",
            "git clean -fdx",
            "npm publish --access public",
            "cargo publish",
            "docker push img",
            "kubectl apply -f x.yaml",
            "kubectl delete pod x",
            "gh pr create --fill",
            "gh pr merge 3",
            "ssh host",
            "scp a host:b",
            "terraform apply",
            "fly deploy",
            "vercel --prod",
            "aws s3 cp a s3://b",
            "sendmail x@example.org",
            "curl -X POST https://example.org",
            "curl -XPUT https://example.org",
            "curl --request DELETE https://example.org",
            "curl --request=PATCH https://example.org",
            "curl -d a=b https://example.org",
            "curl --data=a https://example.org",
            "curl -dfoo https://example.org",
            "curl -F f=@x https://example.org",
            "curl -T file https://example.org",
            "curl --json {} https://example.org",
            "wget --post-data=a https://example.org",
            "wget --method PUT https://example.org",
            "wget --method=DELETE https://example.org",
        ];
        for cmd in asks {
            assert!(always_ask(&lit(cmd)).is_some(), "{cmd}");
        }
        let fine = [
            "git status",
            "git commit -m x",
            "git pull",
            "git reset HEAD x",
            "npm test",
            "cargo build",
            "docker build .",
            "kubectl get pods",
            "gh pr view 3",
            "curl https://example.org",
            "curl -X GET https://example.org",
            "curl -XHEAD https://example.org",
            "curl -fsSL https://example.org",
            "wget https://example.org",
            "wget --method=GET https://example.org",
            "ls -la",
            "rm -rf build",
        ];
        for cmd in fine {
            assert!(always_ask(&lit(cmd)).is_none(), "{cmd}");
        }
    }

    #[test]
    fn unknown_words_that_could_complete_a_match_ask() {
        let git = vec![Word::Lit("git".into()), Word::Dyn("$CMD".into())];
        assert!(always_ask(&git).unwrap().contains("might run"));
        let curl = vec![
            Word::Lit("curl".into()),
            Word::Dyn("$FLAGS".into()),
            Word::Lit("https://example.org".into()),
        ];
        assert!(always_ask(&curl).is_some());
        let curl_method = vec![
            Word::Lit("curl".into()),
            Word::Lit("-X".into()),
            Word::Dyn("$M".into()),
        ];
        assert!(always_ask(&curl_method).is_some());
        let echo = vec![Word::Lit("echo".into()), Word::Dyn("$X".into())];
        assert!(always_ask(&echo).is_none());
    }

    #[test]
    fn finds_recursive_rm_targets() {
        let t = |s: &str| {
            recursive_rm_targets(&lit(s)).map(|v| {
                v.into_iter()
                    .filter_map(Word::lit)
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(
            t("rm -rf build dist"),
            Some(vec!["build".into(), "dist".into()])
        );
        assert_eq!(t("rm -R x"), Some(vec!["x".into()]));
        assert_eq!(t("rm --recursive x"), Some(vec!["x".into()]));
        assert_eq!(t("rm -f -- -r"), None);
        assert_eq!(t("rm x"), None);
        assert_eq!(t("rmdir -r x"), None);
        assert_eq!(t("/bin/rm -fr /tmp/x"), Some(vec!["/tmp/x".into()]));
    }
}
