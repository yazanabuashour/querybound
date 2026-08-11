# Releases

Querybound is pre-1.0. Pin exact versions because any pre-1.0 release may
change the CLI or JSON contracts.

Release tags must match the Cargo package version and point to a commit on
`main`. CI validates that exact commit before building platform binaries. The
release bundle contains the binaries, installer, license, and one
`SHA256SUMS` file.

Repository-level release immutability is enabled before the first release. The
workflow creates a draft, uploads all checksum-bound assets, and publishes only
after the tag and artifact set are complete. Once published, GitHub locks the
release assets and associated tag.

