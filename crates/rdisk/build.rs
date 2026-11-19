//! Validates Rake bundle metadata and embeds the installed-resource policy.
fn main() {
    rake_build::build().expect("rdisk bundle metadata must be valid");
}
