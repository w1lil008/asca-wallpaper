# ASCA converter

Put the converter from your PC here with its source, build files, and usage
instructions. Keep its build entry point in this directory so it can be published
on its own. The wallpaper player and reference decoder both consume the `.asca`
files it produces.

The [ASCA format specification](../docs/ASCA-FORMAT.md) describes the glyph grid
and embedded atlas required by the wallpaper player. The
[Python reference writer](../python/engine/native.py) provides `NativeWriter` for
encoding glyph IDs and foreground and background RGB grids.

## Push the converter as a separate change

From an up-to-date checkout, create a branch before adding the files. Stage just
this directory and push the branch for review.

```sh
git switch -c add-converter
# Copy the converter source and build files into converter/.
git add -- converter/
git commit -m "Add ASCA converter"
git push -u origin add-converter
```

If the converter is already a Git repository, use `git archive HEAD` from that
repository to copy a source snapshot, or push that existing repository directly
to preserve its history.

## Publish the converter as its own private repo

After committing the converter files, run the following from the ASCA Wallpaper
checkout with Git Subtree and an authenticated GitHub CLI:

```sh
gh repo create asca-converter --private
converter_repo=$(gh repo view asca-converter --json url --jq .url)
git subtree push --prefix=converter "$converter_repo" main
```

The standalone repository starts at the contents of `converter/` and receives only
that directory's history.
