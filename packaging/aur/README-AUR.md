# Publishing usque-gui to the AUR

This folder is a ready-to-push AUR package. Publishing needs an AUR
account with an SSH key registered at <https://aur.archlinux.org>
(the maintainer account), so it is a manual step for BlueHat.

## First publish

```bash
git clone ssh://aur@aur.archlinux.org/usque-gui.git aur-usque-gui
cp packaging/aur/PKGBUILD packaging/aur/.SRCINFO packaging/aur/usque-gui.install aur-usque-gui/
cd aur-usque-gui
makepkg --printsrcinfo > .SRCINFO   # regenerate after any PKGBUILD edit
makepkg -si                          # test the build locally first
git add PKGBUILD .SRCINFO usque-gui.install
git commit -m "usque-gui 0.1.0-1"
git push
```

## Updating for a new release

1. Bump `pkgver` in `PKGBUILD` (reset `pkgrel=1`).
2. `makepkg --printsrcinfo > .SRCINFO`
3. `makepkg -si` to verify, then commit and push.

## Notes

- The package builds from the GitHub release tag tarball. The Go core
  is a git submodule, so `prepare()` fetches it at the pinned commit
  and applies `scripts/apply-core-patches.sh`.
- `usque-gui.install` enables the helper unit and renders the F20
  no-prompt polkit rule for the installing user when detectable.
- Test on CachyOS before pushing: install, run the wizard, connect
  TUN, then `paru -R usque-gui` and confirm the unit, policy, rule,
  desktop entries and icons are gone.
