//! The `lit` command: IronVCS under its former name.
//!
//! This is the same program as `ironvcs`, not a wrapper that execs it. A
//! wrapper would need to find the other binary on `PATH`, which fails exactly
//! where the alias matters most -- a non-interactive shell, a container with a
//! trimmed `PATH`, or a direct `execvp` from another program, which is how
//! most tools and agents invoke a VCS. A shell alias has the same problem and
//! does not survive a script at all.
//!
//! `lit --help` says `lit`, because help that renames the command the reader
//! just typed is help that cannot be pasted back. `ironvcs::cli` picks the
//! name up from `argv[0]`.
fn main() {
    ironvcs::cli::main()
}
