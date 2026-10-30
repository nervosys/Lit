//! The `ironvcs` command.
//!
//! Everything lives in `ironvcs::cli` so that this binary and `lit`, the same
//! program under its former name, are built from one source rather than one
//! being a shim that re-executes the other.
fn main() {
    ironvcs::cli::main()
}
