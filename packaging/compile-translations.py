"""Compiles po/*.po for the Windows and macOS packages, which cannot count on
msgfmt. Usage: compile-translations.py OUTPUT_DIR (from the source folder).
Needs polib."""
import pathlib
import sys

import polib

for po in sorted(pathlib.Path("po").glob("*.po")):
    out = pathlib.Path(sys.argv[1], po.stem, "LC_MESSAGES", "putter.mo")
    out.parent.mkdir(parents=True, exist_ok=True)
    polib.pofile(str(po)).save_as_mofile(str(out))
