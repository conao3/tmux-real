# tmux-real

## Release

Register `conao3/tmux-real` and `release.yml` as a trusted publisher on crates.io without an environment.
From the repository root, run:

```sh
gh workflow run release.yml --ref master -f version_bump=patch
```

Choose `patch`, `minor`, or `major`. The workflow verifies the package, pushes the
version commit and tag together, publishes to crates.io via OIDC, and creates a GitHub Release.
