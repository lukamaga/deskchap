//! Snapshots of a git work tree and the diff between two of them, for the second
//! opinion.
//!
//! A snapshot is a tree object that `git write-tree` builds from a temporary
//! index (a copy of the real one, so unchanged files are not hashed again) after
//! `git add -A`. The real index, the working tree, the stash and the refs stay
//! as they are; git only adds objects to its object store.

use crate::proc;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// Fewer changed lines than this are not reviewed.
pub const MIN_LINES: usize = 3;
/// More changed lines than this are cut to the largest code files.
pub const MAX_LINES: usize = 3000;
/// More bytes than this are cut the same way: a few very long lines (minified
/// or generated code) must not make a huge review.
pub const MAX_BYTES: usize = 512 * 1024;
/// Untracked files larger than this are left out of a snapshot.
pub const MAX_UNTRACKED_BYTES: u64 = 1024 * 1024;
/// A folder with more untracked files than this is not reviewed.
const MAX_UNTRACKED_FILES: usize = 5000;
/// The diff is read up to this many bytes.
const MAX_DIFF_BYTES: usize = 16 * 1024 * 1024;
const GIT_TIMEOUT: Duration = Duration::from_secs(60);

/// Files that are not code: text, images and lock files.
const NOT_CODE_EXT: [&str; 18] = [
    "md", "markdown", "txt", "text", "rst", "adoc", "png", "jpg", "jpeg", "gif", "webp", "svg", "ico", "bmp", "tif",
    "tiff", "heic", "avif",
];
const LOCK_FILES: [&str; 12] = [
    "package-lock.json",
    "npm-shrinkwrap.json",
    "cargo.lock",
    "yarn.lock",
    "pnpm-lock.yaml",
    "poetry.lock",
    "gemfile.lock",
    "composer.lock",
    "pipfile.lock",
    "uv.lock",
    "bun.lock",
    "go.sum",
];

/// The change of one task, ready for a reviewer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diff {
    /// The unified diff of the code files.
    pub text: String,
    /// Changed lines in `text`.
    pub lines: usize,
    /// Some code files or lines were left out.
    pub partial: bool,
}

/// What came out of comparing two snapshots.
#[derive(Debug, PartialEq, Eq)]
pub enum Prepared {
    /// Nothing to review, and why.
    Skip(&'static str),
    Review(Diff),
}

/// The top folder of the git work tree that holds `folder`. Looks for `.git`
/// first, so git never runs for other folders (on a Mac without the developer
/// tools, running git asks to install them).
pub fn work_tree(folder: &Path) -> Option<PathBuf> {
    folder.ancestors().find(|d| d.join(".git").exists())?;
    let out = git(folder, &["rev-parse", "--show-toplevel"], None, b"").ok()?;
    let top = String::from_utf8(out).ok()?;
    let top = top.trim_end_matches(['\r', '\n']);
    (!top.is_empty()).then(|| PathBuf::from(top))
}

/// A git command in `dir`, with `index` as the index file when given. Settings
/// that would run other programs or write to the real repository are off.
fn git_cmd(dir: &Path, args: &[&str], index: Option<&Path>) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir);
    cmd.args(["-c", "core.splitIndex=false", "-c", "core.fsmonitor=false", "-c", "core.quotePath=false"]);
    cmd.args(args);
    for v in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY", "GIT_EXTERNAL_DIFF"] {
        cmd.env_remove(v);
    }
    cmd.env("GIT_OPTIONAL_LOCKS", "0").env("GIT_TERMINAL_PROMPT", "0");
    if let Some(i) = index {
        cmd.env("GIT_INDEX_FILE", i);
    }
    cmd
}

/// Runs git and returns its output; a failure or too much output is an error.
fn git(dir: &Path, args: &[&str], index: Option<&Path>, stdin: &[u8]) -> Result<Vec<u8>, String> {
    let out = proc::run(git_cmd(dir, args, index), stdin, GIT_TIMEOUT, MAX_DIFF_BYTES)
        .map_err(|e| format!("git {}: {e}", args[0]))?;
    if !out.success {
        return Err(format!("git {} failed: {}", args[0], out.error_text()));
    }
    if out.truncated {
        return Err(format!("git {}: too much output", args[0]));
    }
    Ok(out.stdout)
}

/// A temporary file that is removed when dropped.
struct TempFile(PathBuf);

impl TempFile {
    fn new(kind: &str) -> TempFile {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        TempFile(std::env::temp_dir().join(format!("tamagent-{kind}-{}-{n}", std::process::id())))
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Builds a tree object of the work tree at `top`, as `git add -A` would stage
/// it, and returns its id. Untracked files that `.gitignore` excludes, those
/// larger than `MAX_UNTRACKED_BYTES` and repositories inside it are left out.
/// A submodule is only its commit id, and the diff leaves it out.
pub fn snapshot(top: &Path) -> Result<String, String> {
    let index = TempFile::new("index");
    let real = git(top, &["rev-parse", "--git-path", "index"], None, b"")?;
    let real = top.join(String::from_utf8_lossy(&real).trim_end_matches(['\r', '\n']));
    if real.is_file() {
        std::fs::copy(&real, &index.0).map_err(|e| format!("cannot copy the index: {e}"))?;
    }
    let untracked = git(top, &["ls-files", "-z", "--others", "--exclude-standard"], Some(&index.0), b"")?;
    let untracked: Vec<&[u8]> = untracked.split(|b| *b == 0).filter(|p| !p.is_empty()).collect();
    if untracked.len() > MAX_UNTRACKED_FILES {
        return Err(format!("more than {MAX_UNTRACKED_FILES} untracked files"));
    }
    // Left out: large files, and git repositories inside the work tree that are
    // not submodules (listed as `dir/`), which `git add` would fail on when they
    // have no commit yet.
    let left_out: Vec<&[u8]> = untracked
        .into_iter()
        .filter_map(|p| {
            if let Some(dir) = p.strip_suffix(b"/") {
                return Some(dir);
            }
            let path = top.join(String::from_utf8_lossy(p).as_ref());
            std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() > MAX_UNTRACKED_BYTES).then_some(p)
        })
        .collect();
    // The pathspecs go on stdin, so many large files cannot make the command line too long.
    let mut specs = b".\0".to_vec();
    for p in left_out {
        specs.extend_from_slice(b":(exclude,literal)");
        specs.extend_from_slice(p);
        specs.push(0);
    }
    git(top, &["add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"], Some(&index.0), &specs)?;
    let tree = git(top, &["write-tree"], Some(&index.0), b"")?;
    let tree = String::from_utf8_lossy(&tree).trim().to_string();
    if tree.len() < 40 || !tree.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("unexpected tree id {tree:?}"));
    }
    Ok(tree)
}

/// Not code: Markdown, text, images and lock files.
pub fn is_code(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    !LOCK_FILES.contains(&name.as_str()) && !NOT_CODE_EXT.contains(&ext)
}

/// One file of a unified diff.
#[derive(Debug)]
struct Chunk<'a> {
    path: String,
    text: &'a str,
    binary: bool,
    /// Added and removed lines.
    lines: usize,
}

/// `a/x b/x` from a `diff --git` line gives `x`. Renames are off, so both
/// sides are the same path; quoted paths are unquoted only roughly, which is
/// enough to tell code from other files.
fn header_path(header: &str) -> String {
    let rest = header.trim_start_matches("diff --git ").trim_end();
    let half = rest.len().saturating_sub(1) / 2;
    let side = rest.get(..half).unwrap_or(rest);
    let side = side.trim_matches('"');
    side.strip_prefix("a/").unwrap_or(side).replace("\\\"", "\"")
}

/// Splits a unified diff into files and counts their changed lines.
fn chunks(diff: &str) -> Vec<Chunk<'_>> {
    let mut starts: Vec<usize> = Vec::new();
    let mut at = 0;
    for line in diff.split_inclusive('\n') {
        if line.starts_with("diff --git ") {
            starts.push(at);
        }
        at += line.len();
    }
    starts.push(diff.len());
    starts
        .windows(2)
        .map(|w| {
            let text = &diff[w[0]..w[1]];
            let mut lines = text.split_inclusive('\n');
            let header = lines.next().unwrap_or("");
            let (mut in_hunk, mut binary, mut changed) = (false, false, 0);
            for l in lines {
                if l.starts_with("@@") {
                    in_hunk = true;
                } else if !in_hunk && (l.starts_with("Binary files ") || l.starts_with("GIT binary patch")) {
                    binary = true;
                } else if in_hunk && (l.starts_with('+') || l.starts_with('-')) {
                    changed += 1;
                }
            }
            Chunk { path: header_path(header), text, binary, lines: changed }
        })
        .collect()
}

/// The first part of a file's diff with at most `max` changed lines and
/// `max_bytes` bytes, and its changed lines.
fn cut(text: &str, max: usize, max_bytes: usize) -> (&str, usize) {
    let (mut at, mut in_hunk, mut changed) = (0, false, 0);
    for l in text.split_inclusive('\n') {
        if at + l.len() > max_bytes {
            break;
        }
        if l.starts_with("@@") {
            in_hunk = true;
        } else if in_hunk && (l.starts_with('+') || l.starts_with('-')) {
            if changed == max {
                break;
            }
            changed += 1;
        }
        at += l.len();
    }
    (&text[..at], changed)
}

/// Picks what a reviewer sees from a unified diff: code files only. Skips an
/// empty diff, one with only non-code files and one with fewer than `MIN_LINES`
/// changed lines. Over `MAX_LINES` or `MAX_BYTES` it keeps the largest code
/// files that fit in both, or the first `MAX_LINES` changed lines of the largest
/// when even it does not. Files with very long lines that do not fit are left
/// out, or only their first part is kept when nothing else fits.
pub fn select(diff: &str, cut_short: bool) -> Prepared {
    let all = chunks(diff);
    if all.is_empty() {
        return Prepared::Skip("no changes");
    }
    let code: Vec<&Chunk> = all.iter().filter(|c| !c.binary && is_code(&c.path)).collect();
    if code.is_empty() {
        return Prepared::Skip("no code files changed");
    }
    let total: usize = code.iter().map(|c| c.lines).sum();
    if total < MIN_LINES {
        return Prepared::Skip("fewer than 3 lines changed");
    }
    let bytes: usize = code.iter().map(|c| c.text.len()).sum();
    let mut keep: Vec<(usize, &str, usize)> = Vec::new();
    let mut partial = cut_short;
    if total <= MAX_LINES && bytes <= MAX_BYTES {
        keep = code.iter().enumerate().map(|(i, c)| (i, c.text, c.lines)).collect();
    } else {
        partial = true;
        let mut by_size: Vec<(usize, &&Chunk)> = code.iter().enumerate().collect();
        by_size.sort_by(|a, b| b.1.lines.cmp(&a.1.lines).then(a.0.cmp(&b.0)));
        let (mut room, mut room_bytes) = (MAX_LINES, MAX_BYTES);
        for &(i, c) in &by_size {
            if c.lines <= room && c.text.len() <= room_bytes {
                room -= c.lines;
                room_bytes -= c.text.len();
                keep.push((i, c.text, c.lines));
            } else if keep.is_empty() && c.lines > MAX_LINES {
                // Even the largest file is over the cap: its first lines.
                let (text, lines) = cut(c.text, MAX_LINES, MAX_BYTES);
                (room, room_bytes) = (0, 0);
                keep.push((i, text, lines));
            }
        }
        // Only files with very long lines: the first part of one that has a
        // line short enough.
        if keep.iter().all(|k| k.2 == 0) {
            keep = by_size
                .iter()
                .map(|&(i, c)| (i, cut(c.text, MAX_LINES, MAX_BYTES)))
                .find(|(_, (_, lines))| *lines > 0)
                .map(|(i, (text, lines))| (i, text, lines))
                .into_iter()
                .collect();
        }
        if keep.is_empty() {
            return Prepared::Skip("the changed lines are too long");
        }
        keep.sort_by_key(|k| k.0);
    }
    let text: String = keep.iter().map(|k| k.1).collect();
    let lines = keep.iter().map(|k| k.2).sum();
    Prepared::Review(Diff { text, lines, partial })
}

/// The diff between two snapshots of `top`, picked for a reviewer. Submodules
/// are left out: their changes are another repository's.
pub fn diff(top: &Path, before: &str, after: &str) -> Result<Prepared, String> {
    if before == after {
        return Ok(Prepared::Skip("no changes"));
    }
    let args = [
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--no-renames",
        "--no-relative",
        "--ignore-submodules=all",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "-U3",
        before,
        after,
    ];
    let out =
        proc::run(git_cmd(top, &args, None), b"", GIT_TIMEOUT, MAX_DIFF_BYTES).map_err(|e| format!("git diff: {e}"))?;
    if !out.success {
        return Err(format!("git diff failed: {}", out.error_text()));
    }
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    if out.truncated {
        // Drop the last file, which was cut in the middle.
        let last = text.rfind("\ndiff --git ").map_or(0, |i| i + 1);
        text.truncate(last);
    }
    Ok(select(&text, out.truncated))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn file_diff(path: &str, added: usize, removed: usize) -> String {
        let mut d = format!("diff --git a/{path} b/{path}\nindex 1..2 100644\n--- a/{path}\n+++ b/{path}\n");
        d.push_str(&format!("@@ -1,{removed} +1,{added} @@\n"));
        for i in 0..removed {
            d.push_str(&format!("-old {i}\n"));
        }
        for i in 0..added {
            d.push_str(&format!("+new {i}\n"));
        }
        d
    }

    fn review(p: Prepared) -> Diff {
        match p {
            Prepared::Review(d) => d,
            Prepared::Skip(why) => panic!("skipped: {why}"),
        }
    }

    #[test]
    fn code_files() {
        for p in ["src/main.rs", "app.py", "Makefile", "docs/page.mdx", "a.json", "web/index.html"] {
            assert!(is_code(p), "{p}");
        }
        for p in ["README.md", "notes.TXT", "img/logo.png", "a/b/Cargo.lock", "package-lock.json", "pnpm-lock.yaml"] {
            assert!(!is_code(p), "{p}");
        }
        assert_eq!(header_path("diff --git a/src/a b.rs b/src/a b.rs\n"), "src/a b.rs");
        assert_eq!(header_path("diff --git \"a/x\\\"y.rs\" \"b/x\\\"y.rs\"\n"), "x\"y.rs");
    }

    #[test]
    fn filters() {
        assert_eq!(select("", false), Prepared::Skip("no changes"));
        let docs = file_diff("README.md", 50, 0) + &file_diff("Cargo.lock", 10, 10);
        assert_eq!(select(&docs, false), Prepared::Skip("no code files changed"));
        let binary = "diff --git a/app.bin b/app.bin\nindex 1..2\nBinary files a/app.bin and b/app.bin differ\n";
        assert_eq!(select(binary, false), Prepared::Skip("no code files changed"));
        assert_eq!(select(&file_diff("a.rs", 1, 1), false), Prepared::Skip("fewer than 3 lines changed"));
        let small = file_diff("README.md", 40, 0) + &file_diff("a.rs", 2, 1);
        let d = review(select(&small, false));
        assert_eq!((d.lines, d.partial), (3, false));
        assert!(!d.text.contains("README"), "only code files go to the reviewer");
        // Context and header lines do not count.
        let ctx = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,3 +1,3 @@\n keep\n-x\n+y\n keep\n";
        assert_eq!(select(ctx, false), Prepared::Skip("fewer than 3 lines changed"));
    }

    #[test]
    fn cap_keeps_the_largest_code_files() {
        let big = file_diff("big.rs", 2000, 0) + &file_diff("mid.rs", 900, 0) + &file_diff("small.rs", 200, 0);
        let all = file_diff("a.rs", 50, 0) + &big + &file_diff("z.md", 5000, 0);
        let d = review(select(&all, false));
        // 2000 + 900 fit; then 50 fits, 200 does not.
        assert_eq!((d.lines, d.partial), (2950, true));
        assert!(d.text.contains("a/big.rs") && d.text.contains("a/mid.rs") && d.text.contains("a/a.rs"));
        assert!(!d.text.contains("small.rs") && !d.text.contains("z.md"));
        assert!(d.text.find("a/a.rs").unwrap() < d.text.find("a/big.rs").unwrap(), "in diff order");
        // A single file over the cap is cut.
        let d = review(select(&file_diff("huge.rs", 5000, 0), false));
        assert_eq!((d.lines, d.partial), (MAX_LINES, true));
        assert_eq!(d.text.lines().filter(|l| l.starts_with("+new")).count(), MAX_LINES);
        // Exactly at the cap: everything, not partial.
        let d = review(select(&file_diff("x.rs", MAX_LINES, 0), false));
        assert_eq!((d.lines, d.partial), (MAX_LINES, false));
        // A diff cut by the reader is partial.
        assert!(review(select(&file_diff("x.rs", 10, 0), true)).partial);
    }

    #[test]
    fn cap_on_bytes_for_very_long_lines() {
        let line = |c: &str| c.repeat(300 * 1024);
        let min = format!(
            "diff --git a/app.min.js b/app.min.js\n--- a/app.min.js\n+++ b/app.min.js\n@@ -1 +1,2 @@\n-{}\n+{}\n+{}\n",
            line("a"),
            line("b"),
            line("c")
        );
        // A small code change next to a huge minified file: only the small one.
        let d = review(select(&(min.clone() + &file_diff("a.rs", 3, 0)), false));
        assert_eq!((d.lines, d.partial), (3, true));
        assert!(d.text.contains("a/a.rs") && !d.text.contains("app.min.js"), "{}", d.text.len());
        // The huge file alone: its first lines that fit.
        let d = review(select(&min, false));
        assert_eq!((d.lines, d.partial), (1, true));
        assert!(d.text.len() <= MAX_BYTES && d.text.contains("-aaa") && !d.text.contains("+bbb"));
        // Not even one changed line fits.
        let one = format!("diff --git a/x.js b/x.js\n@@ -1 +1,2 @@\n+{}\n+1\n+2\n", "x".repeat(MAX_BYTES + 1));
        assert_eq!(select(&one, false), Prepared::Skip("the changed lines are too long"));
    }

    /// A temporary git repository with a commit, a staged change, a stash, an
    /// ignored file, an untracked file and a large untracked file.
    struct Repo(PathBuf);

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn sh_git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
            .args(args)
            .env("GIT_OPTIONAL_LOCKS", "0")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn repo(name: &str) -> Repo {
        let dir = std::env::temp_dir().join(format!("tamagent-snap-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).unwrap();
        let r = Repo(dir);
        let d = &r.0;
        sh_git(d, &["init", "-q"]);
        fs::write(d.join("src/a.rs"), "fn a() {}\n").unwrap();
        fs::write(d.join(".gitignore"), "target/\n").unwrap();
        sh_git(d, &["add", "-A"]);
        sh_git(d, &["commit", "-q", "--no-verify", "-m", "one"]);
        fs::write(d.join("src/a.rs"), "fn a() { 1 }\n").unwrap();
        sh_git(d, &["stash", "-q"]);
        fs::write(d.join("src/b.rs"), "fn b() {}\n").unwrap();
        sh_git(d, &["add", "src/b.rs"]);
        fs::write(d.join("src/a.rs"), "fn a() { 2 }\n").unwrap();
        fs::write(d.join("new.rs"), "fn n() {}\n").unwrap();
        fs::create_dir_all(d.join("target")).unwrap();
        fs::write(d.join("target/out.rs"), "ignored\n").unwrap();
        fs::write(d.join("big.bin"), vec![1u8; MAX_UNTRACKED_BYTES as usize + 1]).unwrap();
        r
    }

    /// Everything a snapshot must leave as it was.
    #[derive(Debug, PartialEq)]
    struct State {
        index: Vec<u8>,
        head: String,
        stash: String,
        refs: String,
        files: Vec<Vec<u8>>,
    }

    fn state(d: &Path) -> State {
        State {
            index: fs::read(d.join(".git/index")).unwrap(),
            head: sh_git(d, &["rev-parse", "HEAD"]),
            stash: sh_git(d, &["stash", "list"]),
            refs: sh_git(d, &["for-each-ref"]),
            files: ["src/a.rs", "src/b.rs", "new.rs", ".gitignore", "target/out.rs"]
                .iter()
                .map(|f| fs::read(d.join(f)).unwrap())
                .collect(),
        }
    }

    #[test]
    fn snapshots_leave_the_repository_alone() {
        let r = repo("safe");
        let d = &r.0;
        let before = state(d);
        assert!(!before.stash.is_empty(), "the test repository has a stash");
        let top = work_tree(&d.join("src")).unwrap();
        assert_eq!(top.canonicalize().unwrap(), d.canonicalize().unwrap());
        let tree = snapshot(&top).unwrap();
        assert_eq!(state(d), before, "index, HEAD, stash, refs and files are unchanged");
        let names = sh_git(d, &["ls-tree", "-r", "--name-only", &tree]);
        let names: Vec<&str> = names.lines().collect();
        assert_eq!(
            names,
            [".gitignore", "new.rs", "src/a.rs", "src/b.rs"],
            "untracked included, ignored and large not"
        );
        let a = sh_git(d, &["show", &format!("{tree}:src/a.rs")]);
        assert_eq!(a, "fn a() { 2 }\n", "the working tree, not the index");

        // A change after the snapshot, then the diff between the two.
        fs::write(d.join("src/a.rs"), "fn a() {\n    let x = 1;\n    x + 2\n}\n").unwrap();
        fs::write(d.join("notes.md"), "# notes\n").unwrap();
        let after = snapshot(&top).unwrap();
        assert_eq!(state(d).index, before.index, "the index again");
        let got = review(diff(&top, &tree, &after).unwrap());
        assert!(got.text.contains("+    let x = 1;") && !got.text.contains("notes"), "{}", got.text);
        assert_eq!((got.lines, got.partial), (5, false));
        assert_eq!(diff(&top, &after, &after).unwrap(), Prepared::Skip("no changes"));
        assert_eq!(snapshot(&top).unwrap(), after, "same files, same tree");
    }

    #[test]
    fn a_folder_without_git_is_not_a_work_tree() {
        let dir = std::env::temp_dir().join(format!("tamagent-snap-{}-plain", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        // The temp folder itself may be inside a repository on some machines.
        if dir.ancestors().all(|a| !a.join(".git").exists()) {
            assert_eq!(work_tree(&dir), None);
        }
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(work_tree(Path::new("/no/such/folder")), None);
    }

    #[test]
    fn submodules_and_inner_repositories_are_left_out() {
        let dir = std::env::temp_dir().join(format!("tamagent-snap-{}-sub", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let r = Repo(dir);
        let (lib, top) = (r.0.join("lib"), r.0.join("main"));
        for d in [&lib, &top] {
            fs::create_dir_all(d).unwrap();
            sh_git(d, &["init", "-q"]);
            fs::write(d.join("x.rs"), "fn x() {}\n").unwrap();
            sh_git(d, &["add", "-A"]);
            sh_git(d, &["commit", "-q", "--no-verify", "-m", "one"]);
        }
        let lib_url = lib.to_string_lossy().into_owned();
        sh_git(&top, &["-c", "protocol.file.allow=always", "submodule", "add", "-q", &lib_url, "sub"]);
        sh_git(&top, &["commit", "-q", "--no-verify", "-m", "sub"]);
        // Repositories inside the work tree that are not submodules: one with a
        // commit, one without (git add fails on that one).
        for (name, commit) in [("inner", true), ("fresh", false)] {
            let d = top.join(name);
            fs::create_dir_all(&d).unwrap();
            sh_git(&d, &["init", "-q"]);
            fs::write(d.join("i.rs"), "fn i() {}\n").unwrap();
            if commit {
                sh_git(&d, &["add", "-A"]);
                sh_git(&d, &["commit", "-q", "--no-verify", "-m", "one"]);
            }
        }
        let sub = top.join("sub");
        let sub_state = |d: &Path| (fs::read(d.join(".git")).ok(), sh_git(d, &["status", "--porcelain"]));
        let sub_before = sub_state(&sub);
        let index = fs::read(top.join(".git/index")).unwrap();
        let before = snapshot(&top).unwrap();
        // Changes inside the submodule (a new commit) and the inner repositories,
        // and a code change in the main repository.
        fs::write(sub.join("x.rs"), "fn x() { 1 }\nfn y() {}\nfn z() {}\n").unwrap();
        sh_git(&sub, &["commit", "-q", "--no-verify", "-am", "two"]);
        fs::write(top.join("inner/i.rs"), "fn i() { 1 }\nfn j() {}\nfn k() {}\n").unwrap();
        fs::write(top.join("fresh/i.rs"), "fn i() { 1 }\nfn j() {}\nfn k() {}\n").unwrap();
        fs::write(top.join("x.rs"), "fn x() {\n    1\n}\n").unwrap();
        let sub_after = sub_state(&sub);
        let after = snapshot(&top).unwrap();
        assert_eq!(fs::read(top.join(".git/index")).unwrap(), index, "the index is unchanged");
        assert_eq!(sub_state(&sub), sub_after, "the submodule is unchanged");
        assert_eq!(sub_before.0, sub_after.0);
        let names = sh_git(&top, &["ls-tree", "--name-only", &after]);
        assert!(!names.contains("inner") && !names.contains("fresh"), "{names}");
        let d = review(diff(&top, &before, &after).unwrap());
        assert!(d.text.contains("a/x.rs"), "{}", d.text);
        for gone in ["Subproject", "a/sub", "inner", "fresh"] {
            assert!(!d.text.contains(gone), "{gone} in {}", d.text);
        }
    }

    #[test]
    fn a_fresh_repository_without_an_index() {
        let dir = std::env::temp_dir().join(format!("tamagent-snap-{}-fresh", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let r = Repo(dir);
        sh_git(&r.0, &["init", "-q"]);
        fs::write(r.0.join("main.py"), "print(1)\n").unwrap();
        let tree = snapshot(&r.0).unwrap();
        assert!(!r.0.join(".git/index").exists(), "no index was made");
        assert_eq!(sh_git(&r.0, &["ls-tree", "--name-only", &tree]), "main.py\n");
    }
}
