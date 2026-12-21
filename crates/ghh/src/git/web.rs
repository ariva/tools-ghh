//! The pages of a repository on the web: from the address of a remote to
//! the page of a commit, a branch, a tag or a pull request. Ticket G-0070.
//!
//! The address of a remote, the names of refs and the messages of commits
//! are written by others. What leaves here is `http(s)://host/path` with
//! every part checked or encoded, and without the user and password a
//! remote address can carry.

use super::Result;
use super::refs::git;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Command, Stdio};

/// The kind of server: each has its own addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebKind {
    GitHub,
    GitLab,
    Bitbucket,
    /// Codeberg and every other Forgejo or Gitea.
    Codeberg,
}

impl WebKind {
    /// The public servers.
    fn of_host(host: &str) -> Option<Self> {
        match host {
            "github.com" => Some(Self::GitHub),
            "gitlab.com" => Some(Self::GitLab),
            "bitbucket.org" => Some(Self::Bitbucket),
            "codeberg.org" => Some(Self::Codeberg),
            _ => None,
        }
    }

    /// A value of the setting `global.web_hosts`. Not Bitbucket: the one
    /// people run themselves has other addresses than bitbucket.org.
    fn of_setting(value: &str) -> Option<Self> {
        match value.trim().to_lowercase().as_str() {
            "github" => Some(Self::GitHub),
            "gitlab" => Some(Self::GitLab),
            "gitea" | "forgejo" => Some(Self::Codeberg),
            _ => None,
        }
    }

    /// The number of the pull request in the message of the commit that
    /// merged it. Only the forms the server itself writes: a `#42`
    /// elsewhere in a message is any issue.
    pub fn pull_request_in(self, message: &str) -> Option<u32> {
        let subject = message.lines().next().unwrap_or("").trim_end();
        // "title (#42)": a squash merge.
        let at_the_end = |open: &str| {
            let (_, number) = subject.strip_suffix(')')?.rsplit_once(open)?;
            number.parse().ok()
        };
        match self {
            Self::GitHub => subject
                .strip_prefix("Merge pull request #")
                .and_then(|rest| rest.split(' ').next()?.parse().ok())
                .or_else(|| at_the_end("(#")),
            // "Merge pull request 'title' (#42) from branch into main".
            Self::Codeberg => subject
                .strip_prefix("Merge pull request ")
                .and_then(|rest| rest.rsplit_once("' (#")?.1.split(')').next()?.parse().ok())
                .or_else(|| at_the_end("(#")),
            Self::Bitbucket => at_the_end("(pull request #"),
            Self::GitLab => (message.lines().rev())
                .find_map(|line| line.trim().strip_prefix("See merge request ")?.rsplit_once('!')?.1.parse().ok()),
        }
    }
}

/// What to show of a repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebPage {
    Commit(String),
    Branch(String),
    Tag(String),
    PullRequest(u32),
    /// The form for a new pull request from this branch.
    NewPullRequest(String),
}

/// A remote on the web.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebSite {
    /// `https://github.com/org/repo`
    base: String,
    /// `github.com`
    pub host: String,
    /// `None`: a server ghh does not know.
    pub kind: Option<WebKind>,
}

impl WebSite {
    /// The address of `page`; `None` on a server of unknown kind.
    pub fn address(&self, page: &WebPage) -> Option<String> {
        use WebPage::*;
        let path = match (self.kind?, page) {
            (WebKind::GitHub, Commit(hash)) => format!("commit/{}", encoded(hash)),
            (WebKind::GitHub, Branch(name)) => format!("tree/{}", encoded(name)),
            (WebKind::GitHub, Tag(name)) => format!("releases/tag/{}", encoded(name)),
            (WebKind::GitHub, PullRequest(number)) => format!("pull/{number}"),
            (WebKind::GitHub, NewPullRequest(branch)) => format!("compare/{}?expand=1", encoded(branch)),

            (WebKind::GitLab, Commit(hash)) => format!("-/commit/{}", encoded(hash)),
            (WebKind::GitLab, Branch(name)) => format!("-/tree/{}", encoded(name)),
            (WebKind::GitLab, Tag(name)) => format!("-/tags/{}", encoded(name)),
            (WebKind::GitLab, PullRequest(number)) => format!("-/merge_requests/{number}"),
            (WebKind::GitLab, NewPullRequest(branch)) => {
                format!("-/merge_requests/new?merge_request%5Bsource_branch%5D={}", encoded(branch))
            }

            (WebKind::Bitbucket, Commit(hash)) => format!("commits/{}", encoded(hash)),
            (WebKind::Bitbucket, Branch(name)) => format!("branch/{}", encoded(name)),
            (WebKind::Bitbucket, Tag(name)) => format!("commits/tag/{}", encoded(name)),
            (WebKind::Bitbucket, PullRequest(number)) => format!("pull-requests/{number}"),
            (WebKind::Bitbucket, NewPullRequest(branch)) => format!("pull-requests/new?source={}", encoded(branch)),

            (WebKind::Codeberg, Commit(hash)) => format!("commit/{}", encoded(hash)),
            (WebKind::Codeberg, Branch(name)) => format!("src/branch/{}", encoded(name)),
            (WebKind::Codeberg, Tag(name)) => format!("src/tag/{}", encoded(name)),
            (WebKind::Codeberg, PullRequest(number)) => format!("pulls/{number}"),
            (WebKind::Codeberg, NewPullRequest(branch)) => format!("compare/{}", encoded(branch)),
        };
        Some(format!("{}/{path}", self.base))
    }
}

/// The name of a ref as part of an address: all but letters, digits,
/// `-._~` and the `/` between its parts is encoded.
fn encoded(text: &str) -> String {
    (text.bytes())
        .map(|byte| match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => char::from(byte).to_string(),
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// The address of a remote, taken apart.
#[derive(Debug, PartialEq)]
struct RemoteAddress {
    /// `http` or `https`.
    scheme: &'static str,
    /// In lower case, with the port of an `http(s)` address. The port of
    /// ssh says nothing about the web.
    host: String,
    port: Option<u16>,
    /// `org/repo`
    path: String,
    /// Reached over ssh: the host can be an alias of `~/.ssh/config`.
    ssh: bool,
}

/// `git@host:org/repo.git`, `ssh://…`, `https://…`, `git://…`. `None` for
/// a folder, another scheme, and for anything that is not a plain host
/// and path.
fn parse_remote(url: &str) -> Option<RemoteAddress> {
    let (scheme, authority, path) = match url.split_once("://") {
        Some((scheme, rest)) => {
            let (authority, path) = rest.split_once('/')?;
            (scheme.to_lowercase(), authority, path)
        }
        // `host:path`, unless a slash comes first: then it is a folder.
        None => {
            let (authority, path) = url.split_once(':')?;
            if authority.contains('/') {
                return None;
            }
            ("ssh".into(), authority, path)
        }
    };
    let ssh = matches!(scheme.as_str(), "ssh" | "git+ssh" | "ssh+git");
    let web = matches!(scheme.as_str(), "http" | "https");
    if !ssh && !web && scheme != "git" {
        return None;
    }
    // The user and the password go: they are nobody's business.
    let host = authority.rsplit('@').next()?;
    let (host, port) = match host.split_once(':') {
        Some((host, port)) => (host, Some(port.parse().ok()?)),
        None => (host, None),
    };
    if !is_host(host) {
        return None;
    }
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path).trim_end_matches('/');
    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() < 2 || parts.iter().any(|part| matches!(*part, "" | "." | "..")) {
        return None;
    }
    // An `http(s)` address has its special characters encoded already.
    let path = if web { path.split('%').map(encoded).collect::<Vec<_>>().join("%") } else { encoded(path) };
    Some(RemoteAddress {
        scheme: if scheme == "http" { "http" } else { "https" },
        host: host.to_lowercase(),
        port: port.filter(|_| web),
        path,
        ssh,
    })
}

/// A name of a host and nothing else: never an option of a command
/// (`-oProxyCommand=…`), never part of a path.
fn is_host(text: &str) -> bool {
    !text.is_empty()
        && !text.starts_with(['-', '.'])
        && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
}

/// The host ssh goes to for `alias`, by `~/.ssh/config`. `ssh -G` only
/// prints the settings, it connects to nothing.
fn ssh_host(alias: &str) -> Option<String> {
    let output = Command::new("ssh").args(["-G", "--", alias]).stdin(Stdio::null()).output().ok()?;
    let host = (String::from_utf8_lossy(&output.stdout).lines())
        .find_map(|line| line.strip_prefix("hostname ").map(str::to_lowercase))?;
    is_host(&host).then_some(host)
}

/// Where the remote address `url` is on the web. `hosts`: the setting
/// `global.web_hosts`, host to kind of server. `resolve` says which host
/// an alias of ssh means; asked only for a host that is not known.
fn site_of(url: &str, hosts: &BTreeMap<String, String>, resolve: impl Fn(&str) -> Option<String>) -> Option<WebSite> {
    let remote = parse_remote(url)?;
    let kind_of = |host: &str| {
        let set = hosts.iter().find(|(name, _)| name.eq_ignore_ascii_case(host));
        set.and_then(|(_, kind)| WebKind::of_setting(kind)).or_else(|| WebKind::of_host(host))
    };
    let mut host = remote.host;
    let mut kind = kind_of(&host);
    if kind.is_none() && remote.ssh && let Some(real) = resolve(&host) {
        kind = kind_of(&real);
        host = real;
    }
    // The hosts for ssh over port 443.
    if let Some(public) = match host.as_str() {
        "ssh.github.com" => Some("github.com"),
        "altssh.gitlab.com" => Some("gitlab.com"),
        "altssh.bitbucket.org" => Some("bitbucket.org"),
        _ => None,
    } {
        host = public.into();
        kind = kind_of(&host);
    }
    let port = remote.port.map_or(String::new(), |port| format!(":{port}"));
    Some(WebSite { base: format!("{}://{host}{port}/{}", remote.scheme, remote.path), host, kind })
}

/// Where `remote` is on the web. `None`: it has no address, or one that
/// is on no web server (a folder).
pub fn web_site(repo_path: &Path, remote: &str, hosts: &BTreeMap<String, String>) -> Option<WebSite> {
    let url = git(repo_path, &["remote", "get-url", "--", remote]).ok()?;
    site_of(url.trim(), hosts, ssh_host)
}

/// Whether `remote` had the commit `hash` when it was last fetched or
/// pushed to: a remote-tracking branch leads to it.
pub fn is_on_remote(repo_path: &Path, remote: &str, hash: &str) -> Result<bool> {
    let refs = format!("refs/remotes/{remote}/");
    let found = git(repo_path, &["for-each-ref", "--count=1", "--format=%(refname)", "--contains", hash, &refs])?;
    Ok(!found.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(url: &str) -> Option<WebSite> {
        let hosts = [("git.example.com", "gitlab"), ("odd.example.com", "what")];
        let hosts = hosts.map(|(host, kind)| (host.to_string(), kind.to_string())).into();
        site_of(url, &hosts, |alias| (alias == "github.com-work").then(|| "github.com".into()))
    }

    #[test]
    fn a_remote_address_becomes_a_web_address() {
        for (url, base) in [
            ("git@github.com:org/repo.git", "https://github.com/org/repo"),
            ("github.com:org/repo", "https://github.com/org/repo"),
            ("git@github.com-work:org/repo.git", "https://github.com/org/repo"),
            ("ssh://git@github.com-work/org/repo.git", "https://github.com/org/repo"),
            ("ssh://git@ssh.github.com:443/org/repo.git", "https://github.com/org/repo"),
            ("https://GitHub.com/org/repo.git/", "https://github.com/org/repo"),
            ("git://codeberg.org/org/repo.git", "https://codeberg.org/org/repo"),
            ("https://gitlab.com/group/sub/repo.git", "https://gitlab.com/group/sub/repo"),
            // The port of ssh is not the one of the web; that of http is.
            ("ssh://git@git.example.com:2222/org/repo.git", "https://git.example.com/org/repo"),
            ("http://git.example.com:8080/org/repo.git", "http://git.example.com:8080/org/repo"),
            ("https://git.example.com/my%20org/repo", "https://git.example.com/my%20org/repo"),
        ] {
            let site = site(url).unwrap_or_else(|| panic!("{url}"));
            assert_eq!(site.base, base, "{url}");
            assert!(site.kind.is_some(), "{url}");
        }
    }

    #[test]
    fn user_and_password_do_not_get_into_the_address() {
        for url in ["https://me:secret@github.com/org/repo.git", "https://secret@github.com/org/repo.git",
            "https://me:se@cret@github.com/org/repo.git"] {
            assert_eq!(site(url).unwrap().base, "https://github.com/org/repo");
        }
    }

    #[test]
    fn what_is_no_web_address_is_none() {
        for url in [
            "/srv/git/repo.git", "../repo.git", "./a:b/repo", "file:///srv/org/repo.git", "C:\\work\\repo",
            "javascript://github.com/org/repo", "ext::sh -c id", "", "github.com", "git@github.com:repo.git",
            "git@-oProxyCommand=id:org/repo", "https://-x/org/repo", "https://github.com/../org/repo",
            "https://git hub.com/org/repo", "https://github.com:x/org/repo",
        ] {
            assert_eq!(site(url), None, "{url}");
        }
        // What is odd in the path stays a path.
        assert_eq!(site("git@github.com:org/a b?c#d$(id).git").unwrap().base, "https://github.com/org/a%20b%3Fc%23d%24%28id%29");
    }

    #[test]
    fn an_unknown_server_has_a_host_and_no_pages() {
        for url in ["git@elsewhere.org:org/repo.git", "https://odd.example.com/org/repo"] {
            let site = site(url).unwrap();
            assert_eq!(site.kind, None);
            assert_eq!(site.address(&WebPage::Branch("main".into())), None);
        }
        assert_eq!(site("git@elsewhere.org:org/repo.git").unwrap().host, "elsewhere.org");
    }

    #[test]
    fn every_server_has_its_own_pages() {
        let pages = |url: &str| {
            let site = site(url).unwrap();
            let pages = [WebPage::Commit("abc1".into()), WebPage::Branch("fix/a#b".into()), WebPage::Tag("v1+x".into()),
                WebPage::PullRequest(42), WebPage::NewPullRequest("fix/a&b".into())];
            pages.map(|page| site.address(&page).unwrap().strip_prefix(&site.base).unwrap().to_string())
        };
        assert_eq!(pages("git@github.com:o/r"), [
            "/commit/abc1", "/tree/fix/a%23b", "/releases/tag/v1%2Bx", "/pull/42", "/compare/fix/a%26b?expand=1",
        ]);
        assert_eq!(pages("git@git.example.com:o/r"), [
            "/-/commit/abc1", "/-/tree/fix/a%23b", "/-/tags/v1%2Bx", "/-/merge_requests/42",
            "/-/merge_requests/new?merge_request%5Bsource_branch%5D=fix/a%26b",
        ]);
        assert_eq!(pages("git@bitbucket.org:o/r"), [
            "/commits/abc1", "/branch/fix/a%23b", "/commits/tag/v1%2Bx", "/pull-requests/42",
            "/pull-requests/new?source=fix/a%26b",
        ]);
        assert_eq!(pages("git@codeberg.org:o/r"), [
            "/commit/abc1", "/src/branch/fix/a%23b", "/src/tag/v1%2Bx", "/pulls/42", "/compare/fix/a%26b",
        ]);
    }

    #[test]
    fn the_pull_request_is_read_from_the_message_of_the_server() {
        use WebKind::*;
        for (kind, message, number) in [
            (GitHub, "Merge pull request #42 from org/fix\n\nTitle", Some(42)),
            (GitHub, "fix: tabs (#42)", Some(42)),
            (GitHub, "Revert \"fix: tabs (#41)\" (#42)", Some(42)),
            (GitHub, "fix #42: tabs", None),
            (GitHub, "fix (#42) tabs", None),
            (GitHub, "fix: tabs\n\nsee (#42)", None),
            (GitHub, "fix: tabs (#99999999999)", None),
            (Codeberg, "Merge pull request 'fix (#7)' (#42) from fix into main", Some(42)),
            (Codeberg, "fix: tabs (#42)", Some(42)),
            (Bitbucket, "Merged in fix (pull request #42)", Some(42)),
            (Bitbucket, "fix (#42)", None),
            (GitLab, "Merge branch 'fix' into 'main'\n\nTitle\n\nSee merge request org/sub/repo!42", Some(42)),
            (GitLab, "fix (#42)", None),
            (GitHub, "", None),
        ] {
            assert_eq!(kind.pull_request_in(message), number, "{kind:?} {message}");
        }
    }
}
