//! Bounded, borrowed boot configuration. No shell expansion or test oracle.
//!
//! A plan selects directories and supplies labels/budgets to the bootstrap
//! runner, including explicit program selection and literal argv for one
//! command. Parse the whole plan before claiming a device or emitting markers.

use alloc::vec::Vec;

use crate::fs::namespace::{Binding, MAX_BINDINGS};

const MAX_BYTES: usize = 65536;
const MAX_GROUPS: usize = 24;
const MAX_SELECTED: usize = 1024;
const MAX_BUDGET_SECONDS: u16 = 1200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bindings<'a> {
    entries: [Binding<'a>; MAX_BINDINGS],
    len: usize,
}
impl<'a> Bindings<'a> {
    const EMPTY: Self = Self {
        entries: [Binding {
            at: b"/",
            source: b"/",
            file: false,
            optional: false,
        }; MAX_BINDINGS],
        len: 0,
    };
    pub fn as_slice(&self) -> &[Binding<'a>] {
        &self.entries[..self.len]
    }
    fn contains(&self, at: &[u8]) -> bool {
        self.as_slice().iter().any(|entry| entry.at == at)
    }
    fn push(&mut self, entry: Binding<'a>) {
        self.entries[self.len] = entry;
        self.len += 1;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Group<'a> {
    pub label: &'a str,
    pub directory: &'a [u8],
    pub budget_seconds: u16,
    // Borrow the validated directive line instead of allocating program names.
    selection: Option<&'a str>,
    pub library_env: Option<&'a [u8]>,
    pub command: Option<Command<'a>>,
    bindings: Bindings<'a>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Command<'a> {
    pub executable: &'a [u8],
    args: &'a str,
}

#[derive(Clone)]
struct CommandArgs<'a> {
    rest: &'a str,
}

impl<'a> CommandArgs<'a> {
    fn next_checked(&mut self) -> Result<Option<&'a [u8]>, &'static str> {
        self.rest = self
            .rest
            .trim_start_matches(|c: char| c.is_ascii_whitespace());
        if self.rest.is_empty() {
            return Ok(None);
        }
        if let Some(after_open) = self.rest.strip_prefix('\'') {
            let Some(end) = after_open.find('\'') else {
                return Err("unterminated quoted argument");
            };
            let token = &after_open[..end];
            let tail = &after_open[end + 1..];
            if !tail.is_empty() && !tail.as_bytes()[0].is_ascii_whitespace() {
                return Err("quoted argument must end at whitespace");
            }
            if token.bytes().any(|b| b < 0x20 || b == 0x7f) {
                return Err("invalid command arguments");
            }
            self.rest = tail;
            return Ok(Some(token.as_bytes()));
        }
        let end = self
            .rest
            .find(|c: char| c.is_ascii_whitespace())
            .unwrap_or(self.rest.len());
        let token = &self.rest[..end];
        if token.bytes().any(|b| b < 0x20 || b == 0x7f || b == b'\'') {
            return Err("invalid command arguments");
        }
        self.rest = &self.rest[end..];
        Ok(Some(token.as_bytes()))
    }
}

impl<'a> Iterator for CommandArgs<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        self.next_checked().expect("validated command arguments")
    }
}

impl<'a> Command<'a> {
    pub fn arguments(self) -> impl Iterator<Item = &'a [u8]> + Clone {
        CommandArgs { rest: self.args }
    }
}

impl<'a> Group<'a> {
    pub fn selected(self) -> Option<impl Iterator<Item = &'a [u8]>> {
        self.selection.map(|line| {
            line.split_ascii_whitespace()
                .skip(4 + usize::from(self.library_env.is_some()))
                .map(str::as_bytes)
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlanError {
    pub line: usize,
    pub reason: &'static str,
}

pub struct Plan<'a> {
    groups: Vec<Group<'a>>,
    bindings: Bindings<'a>,
}

impl<'a> Plan<'a> {
    pub fn bindings(&self) -> &[Binding<'a>] {
        self.bindings.as_slice()
    }
    /// A parsed plan has already checked the merged count and target names.
    pub fn bindings_for(&self, group: &Group<'a>) -> Bindings<'a> {
        let mut merged = self.bindings;
        for &entry in group.bindings.as_slice() {
            merged.push(entry);
        }
        merged
    }
    pub fn groups(&self) -> impl Iterator<Item = Group<'a>> + '_ {
        self.groups.iter().copied()
    }
}

/// Accept only canonical absolute directory paths. Neither dot components
/// nor repeated/trailing separators can alias another configured group.
fn directory_valid(path: &str) -> bool {
    if path == "/" {
        return true;
    }
    path.starts_with('/')
        && path.len() <= crate::fs::ext4_file::MAX_PATH
        && path[1..].split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part.bytes().all(|byte| byte >= 0x21 && byte != 0x7f)
        })
}

pub fn parse(input: &[u8]) -> Result<Plan<'_>, PlanError> {
    if input.len() > MAX_BYTES {
        return Err(PlanError {
            line: 0,
            reason: "plan too large",
        });
    }
    let text = core::str::from_utf8(input).map_err(|_| PlanError {
        line: 0,
        reason: "invalid UTF-8",
    })?;
    // The boot caller keeps the plan while running user programs on the same
    // kernel stack. Keep one bounded group allocation instead of an array of
    // inline group bindings on that stack.
    let mut groups = Vec::new();
    groups
        .try_reserve_exact(MAX_GROUPS)
        .map_err(|_| PlanError {
            line: 0,
            reason: "unable to allocate boot groups",
        })?;
    let mut plan = Plan {
        groups,
        bindings: Bindings::EMPTY,
    };
    for (index, line) in text.lines().enumerate() {
        let fail = |reason| PlanError {
            line: index + 1,
            reason,
        };
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut words = line.split_ascii_whitespace();
        let directive = words.next();
        let scoped = matches!(directive, Some("bind-group" | "bind-group-file"));
        if scoped
            || matches!(
                directive,
                Some("bind" | "bind-optional" | "bind-file-optional")
            )
        {
            let label = if scoped {
                Some(words.next().ok_or_else(|| fail("missing binding group"))?)
            } else {
                None
            };
            let at = words.next().ok_or_else(|| fail("missing binding path"))?;
            let source = words.next().ok_or_else(|| fail("missing binding source"))?;
            if words.next().is_some()
                || at == "/"
                || !directory_valid(at)
                || !directory_valid(source)
            {
                return Err(fail("invalid binding"));
            }
            let entry = Binding {
                at: at.as_bytes(),
                source: source.as_bytes(),
                file: matches!(directive, Some("bind-file-optional" | "bind-group-file")),
                optional: matches!(directive, Some("bind-optional" | "bind-file-optional")),
            };
            if plan.bindings.contains(entry.at) {
                return Err(fail("duplicate binding"));
            }
            if let Some(label) = label {
                let group = plan
                    .groups
                    .iter_mut()
                    .find(|group| group.label == label)
                    .ok_or_else(|| fail("binding requires a declared group"))?;
                if group.bindings.contains(entry.at) {
                    return Err(fail("duplicate group binding"));
                }
                if plan.bindings.len + group.bindings.len >= MAX_BINDINGS {
                    return Err(fail("too many bindings for group"));
                }
                group.bindings.push(entry);
            } else {
                if plan.groups().any(|group| group.bindings.contains(entry.at)) {
                    return Err(fail("global binding conflicts with group"));
                }
                if plan.bindings.len == MAX_BINDINGS
                    || plan
                        .groups()
                        .any(|group| plan.bindings.len + group.bindings.len >= MAX_BINDINGS)
                {
                    return Err(fail("too many bindings"));
                }
                plan.bindings.push(entry);
            }
            continue;
        }
        let selected = directive == Some("group-ltp");
        let explicit = directive == Some("group-command");
        if directive != Some("group") && !selected && !explicit {
            return Err(fail("unknown directive"));
        }
        let label = words.next().ok_or_else(|| fail("missing label"))?;
        let directory = words.next().ok_or_else(|| fail("missing directory"))?;
        let seconds = words.next().ok_or_else(|| fail("missing budget"))?;
        let mut library_env = None;
        let mut command = None;
        if selected {
            if let Some(word) = words.clone().next() {
                if let Some(dir) = word.strip_prefix("LD_LIBRARY_PATH=") {
                    if !directory_valid(dir) || dir.contains(':') {
                        return Err(fail("invalid library directory"));
                    }
                    library_env = words.next().map(str::as_bytes);
                }
            }
            let names = words.clone();
            let count = names.clone().count();
            if !(1..=MAX_SELECTED).contains(&count) {
                return Err(fail("invalid selection length"));
            }
            for (index, name) in names.clone().enumerate() {
                if name.len() > 63
                    || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    || names.clone().take(index).any(|n| n == name)
                {
                    return Err(fail("invalid or duplicate program name"));
                }
            }
        } else if explicit {
            let executable = words.next().ok_or_else(|| fail("missing executable"))?;
            if executable == "/" || !directory_valid(executable) {
                return Err(fail("invalid executable path"));
            }
            let exec_end =
                (executable.as_ptr() as usize - line.as_ptr() as usize) + executable.len();
            let args = &line[exec_end..];
            let mut arg_iter = CommandArgs { rest: args };
            let mut arg_count = 0usize;
            while arg_iter.next_checked().map_err(fail)?.is_some() {
                arg_count += 1;
                if arg_count >= crate::exec::MAX_ENTRIES {
                    return Err(fail("invalid command arguments"));
                }
            }
            command = Some(Command {
                executable: executable.as_bytes(),
                args,
            });
        } else if words.next().is_some() {
            return Err(fail("unexpected field"));
        }
        if label.len() > 64
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(fail("invalid label"));
        }
        if !directory_valid(directory) {
            return Err(fail("invalid directory"));
        }
        let budget_seconds = seconds.parse::<u16>().map_err(|_| fail("invalid budget"))?;
        if !(1..=MAX_BUDGET_SECONDS).contains(&budget_seconds) {
            return Err(fail("budget outside 1..1200 seconds"));
        }
        if plan.groups().any(|g| {
            g.label == label
                || (g.command.is_none() && command.is_none() && g.directory == directory.as_bytes())
        }) {
            return Err(fail("duplicate label or directory"));
        }
        if plan.groups.len() == MAX_GROUPS {
            return Err(fail("too many groups"));
        }
        plan.groups.push(Group {
            label,
            directory: directory.as_bytes(),
            budget_seconds,
            selection: selected.then_some(line),
            library_env,
            command,
            bindings: Bindings::EMPTY,
        });
    }
    if plan.groups.is_empty() {
        return Err(PlanError {
            line: 0,
            reason: "empty plan",
        });
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_bindings_are_explicit_bounded_and_independent_of_groups() {
        let p =
            parse(b"bind-optional /lib /libraries\ngroup a /apps 5\nbind /alias /real\n").unwrap();
        assert_eq!(p.groups().count(), 1);
        assert!(p.bindings()[0].optional);
        assert_eq!(p.bindings()[1].at, b"/alias");
        for bad in [
            "bind / /root",
            "bind /a/../b /source",
            "bind /a relative",
            "bind /x /y extra",
            "bind /lib /one\nbind /lib /two",
        ] {
            assert!(parse(alloc::format!("group a /apps 5\n{bad}").as_bytes()).is_err());
        }
    }

    #[test]
    fn group_bindings_are_isolated_and_count_global_entries() {
        let plan = parse(b"bind /lib /libs\ngroup-command a /a 10 /a/tool\nbind-group a /bin /a\nbind-group-file a /bin/ls /a/tool\ngroup-command b /b 10 /b/tool\nbind-group b /bin /b").unwrap();
        let mut groups = plan.groups();
        let a = plan.bindings_for(&groups.next().unwrap());
        let b = plan.bindings_for(&groups.next().unwrap());
        assert_eq!(a.as_slice().len(), 3);
        assert!(a.as_slice()[2].file && !a.as_slice()[2].optional);
        assert_eq!(a.as_slice()[1].source, b"/a");
        assert_eq!(b.as_slice()[1].source, b"/b");
        assert_eq!(plan.bindings().len(), 1);
        for bad in [
            "bind-group unknown /bin /a",
            "bind-group a /bin /a\nbind /bin /b",
            "bind /bin /b\nbind-group a /bin /a",
            "bind-group a /bin /a\nbind-group a /bin /b",
        ] {
            assert!(
                parse(alloc::format!("group-command a /a 10 /a/tool\n{bad}").as_bytes()).is_err()
            );
        }
        let mut capacity =
            alloc::string::String::from("group-command a /a 10 /a/tool\nbind-group a /bin /a\n");
        for n in 0..MAX_BINDINGS {
            capacity.push_str(&alloc::format!("bind /dir{n} /a\n"));
        }
        assert!(parse(capacity.as_bytes()).is_err());
    }

    #[test]
    fn plan_order_labels_and_budgets_come_from_input() {
        let plan = parse(b"# policy\ngroup alpha /apps/first 7\ngroup beta /other 23\n").unwrap();
        let groups: alloc::vec::Vec<_> = plan.groups().collect();
        assert_eq!(
            groups[0],
            Group {
                label: "alpha",
                directory: b"/apps/first",
                budget_seconds: 7,
                selection: None,
                library_env: None,
                command: None,
                bindings: Bindings::EMPTY,
            }
        );
        assert_eq!(groups[1].budget_seconds, 23);
    }

    #[test]
    fn ltp_selection_and_file_bindings_are_bounded_and_explicit() {
        let plan = parse(b"bind-file-optional /lib/ld /musl/lib/libc.so\ngroup-ltp ltp-musl /musl 15 LD_LIBRARY_PATH=/musl/lib exit01 getpid01\n").unwrap();
        let names: alloc::vec::Vec<_> = plan.groups().next().unwrap().selected().unwrap().collect();
        assert_eq!(names, [b"exit01".as_slice(), b"getpid01".as_slice()]);
        assert!(plan.bindings()[0].file && plan.bindings()[0].optional);
        assert_eq!(
            plan.groups().next().unwrap().library_env,
            Some(b"LD_LIBRARY_PATH=/musl/lib".as_slice())
        );
        for bad in [
            "group-ltp ltp /musl 15",
            "group-ltp ltp /musl 15 case case",
            "group-ltp ltp /musl 15 ../case",
            "group-ltp ltp /musl 15 LD_LIBRARY_PATH=/a:/b exit01",
        ] {
            assert!(parse(bad.as_bytes()).is_err(), "{bad}");
        }
        let mut full = alloc::string::String::from("group-ltp ltp /musl 15");
        for index in 0..MAX_SELECTED {
            full.push_str(&alloc::format!(" case{index}"));
        }
        let plan = parse(full.as_bytes()).unwrap();
        assert_eq!(
            plan.groups().next().unwrap().selected().unwrap().count(),
            MAX_SELECTED
        );
        full.push_str(" one_too_many");
        assert!(parse(full.as_bytes()).is_err());
    }

    #[test]
    fn default_plans_fit_the_group_limit_and_configured_budgets() {
        assert!(
            core::mem::size_of::<Plan<'_>>()
                <= core::mem::size_of::<Bindings<'_>>() + 4 * core::mem::size_of::<usize>()
        );
        for bytes in [
            include_bytes!("../../config/boot-plan.conf").as_slice(),
            include_bytes!("../../config/boot-plan-la.conf").as_slice(),
        ] {
            let plan = parse(bytes).unwrap();
            assert_eq!(plan.groups().count(), MAX_GROUPS);
            // Directory and LTP groups apply their budget per ELF.
            let budget: u32 = plan.groups().map(|g| u32::from(g.budget_seconds)).sum();
            assert_eq!(budget, 5060);
        }
    }

    #[test]
    fn commands_keep_literal_order_and_can_share_working_directory() {
        let plan = parse(b"group-command suite-a /apps 20 /apps/tool sh /apps/suite.sh $literal\ngroup-command suite-b /apps 20 /apps/other").unwrap();
        let mut groups = plan.groups();
        let first = groups.next().unwrap();
        assert_eq!(first.directory, b"/apps");
        let command = first.command.unwrap();
        assert_eq!(command.executable, b"/apps/tool");
        assert!(command
            .arguments()
            .eq([b"sh".as_slice(), b"/apps/suite.sh", b"$literal"]));
        assert_eq!(
            groups.next().unwrap().command.unwrap().arguments().count(),
            0
        );
        for line in [
            "group-command x /apps 5",
            "group-command x /apps 5 tool",
            "group-command x /apps 5 /",
            "group-command x /apps 5 /apps/tool bad\0arg",
            "group-command x /apps 5 /apps/tool 'unterminated",
            "group-command x /apps 5 /apps/tool 'quoted'trailing",
            "group-command x /apps 5 /apps/tool bad'quote",
            "group-command x /apps 5 /apps/tool\ngroup-command x /apps 5 /apps/other",
        ] {
            assert!(parse(line.as_bytes()).is_err(), "{line}");
        }
        let quoted =
            parse(b"group-command q /apps 20 /apps/tool sh -c 'echo \"a b\"; true'").unwrap();
        let qcmd = quoted.groups().next().unwrap().command.unwrap();
        assert!(qcmd
            .arguments()
            .eq([b"sh".as_slice(), b"-c", b"echo \"a b\"; true",]));
    }

    #[test]
    fn invalid_lines_do_not_return_a_partial_plan() {
        for line in [
            "shell /bin/sh",
            "group x /dir 0",
            "group x /dir 1201",
            "group x /dir -1",
            "group x /dir 1 extra",
            "group x# /dir 1",
            "group x ../dir 1",
            "group x /a/../b 1",
            "group x /a//b 1",
            "group x /a/ 1",
            "group x /a\0b 1",
        ] {
            let input = alloc::format!("group first /good 5\n{line}\n");
            assert_eq!(parse(input.as_bytes()).err().unwrap().line, 2, "{line}");
        }
    }

    #[test]
    fn duplicates_empty_oversized_and_too_many_groups_are_refused() {
        assert!(parse(b"# nothing").is_err());
        assert!(parse(b"group a /one 1\ngroup a /two 2").is_err());
        assert!(parse(b"group a /one 1\ngroup b /one 2").is_err());
        assert!(parse(&alloc::vec![b' '; MAX_BYTES + 1]).is_err());
        let mut input = alloc::string::String::new();
        for i in 0..=MAX_GROUPS {
            input.push_str(&alloc::format!("group a{i} /dir{i} 1\n"));
        }
        assert!(parse(input.as_bytes()).is_err());
        assert!(parse(&[0xff]).is_err());
    }
}
