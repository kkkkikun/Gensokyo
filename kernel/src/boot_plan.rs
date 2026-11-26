//! Bounded, borrowed boot configuration. No shell expansion or test oracle.
//!
//! A plan selects directories and supplies labels/budgets to the bootstrap
//! runner, including explicit program selection. It contains no expected output. Parse the
//! whole plan before claiming a device or emitting any group markers.

const MAX_BYTES: usize = 4096;
const MAX_GROUPS: usize = 8;
const MAX_SELECTED: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Group<'a> {
    pub label: &'a str,
    pub directory: &'a [u8],
    pub budget_seconds: u16,
    // Borrow the validated directive line instead of allocating program names.
    selection: Option<&'a str>,
    pub library_env: Option<&'a [u8]>,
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
    groups: [Option<Group<'a>>; MAX_GROUPS],
    length: usize,
    bindings: [crate::fs::namespace::Binding<'a>; crate::fs::namespace::MAX_BINDINGS],
    binding_count: usize,
}

impl<'a> Plan<'a> {
    pub fn bindings(&self) -> &[crate::fs::namespace::Binding<'a>] {
        &self.bindings[..self.binding_count]
    }
    pub fn groups(&self) -> impl Iterator<Item = Group<'a>> + '_ {
        self.groups.iter().flatten().copied()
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
    let mut plan = Plan {
        groups: [None; MAX_GROUPS],
        length: 0,
        bindings: [crate::fs::namespace::Binding {
            at: b"/",
            source: b"/",
            file: false,
            optional: false,
        }; crate::fs::namespace::MAX_BINDINGS],
        binding_count: 0,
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
        if matches!(
            directive,
            Some("bind" | "bind-optional" | "bind-file-optional")
        ) {
            let at = words.next().ok_or_else(|| fail("missing binding path"))?;
            let source = words.next().ok_or_else(|| fail("missing binding source"))?;
            if words.next().is_some()
                || at == "/"
                || !directory_valid(at)
                || !directory_valid(source)
            {
                return Err(fail("invalid binding"));
            }
            if plan.bindings().iter().any(|b| b.at == at.as_bytes()) {
                return Err(fail("duplicate binding"));
            }
            if plan.binding_count == crate::fs::namespace::MAX_BINDINGS {
                return Err(fail("too many bindings"));
            }
            plan.bindings[plan.binding_count] = crate::fs::namespace::Binding {
                at: at.as_bytes(),
                source: source.as_bytes(),
                file: directive == Some("bind-file-optional"),
                optional: directive != Some("bind"),
            };
            plan.binding_count += 1;
            continue;
        }
        let selected = directive == Some("group-ltp");
        if directive != Some("group") && !selected {
            return Err(fail("unknown directive"));
        }
        let label = words.next().ok_or_else(|| fail("missing label"))?;
        let directory = words.next().ok_or_else(|| fail("missing directory"))?;
        let seconds = words.next().ok_or_else(|| fail("missing budget"))?;
        let mut library_env = None;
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
        if !(1..=300).contains(&budget_seconds) {
            return Err(fail("budget outside 1..300 seconds"));
        }
        if plan
            .groups()
            .any(|g| g.label == label || g.directory == directory.as_bytes())
        {
            return Err(fail("duplicate label or directory"));
        }
        if plan.length == MAX_GROUPS {
            return Err(fail("too many groups"));
        }
        plan.groups[plan.length] = Some(Group {
            label,
            directory: directory.as_bytes(),
            budget_seconds,
            selection: selected.then_some(line),
            library_env,
        });
        plan.length += 1;
    }
    if plan.length == 0 {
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
            "group-ltp ltp /musl 15 a b c d e f g h i",
        ] {
            assert!(parse(bad.as_bytes()).is_err(), "{bad}");
        }
    }

    #[test]
    fn invalid_lines_do_not_return_a_partial_plan() {
        for line in [
            "shell /bin/sh",
            "group x /dir 0",
            "group x /dir 301",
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
