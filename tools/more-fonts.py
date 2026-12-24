#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = ["fonttools==4.69.1"]
# ///
"""先に読む書体に無い字を、小さく分けて `crates/app/assets/fonts/more/` に作る。

元は、notofonts/noto-cjk の公式の全部入り。先に読む書体と同じ版なので、太さも形もそろう。先に読む書体か、元の版を変えたら、
作り直してコミットする。

    uv run tools/more-fonts.py <NotoSansCJKjp-Regular-Subset.otf（egpui の assets/fonts にある）>

ファイルの名前は「more-書体-初めの字-終わりの字.otf」で、書体名も同じ。`list.txt` に、その一覧を書く。
"""

import hashlib
import io
import sys
import unicodedata
import urllib.request
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

from fontTools import subset
from fontTools.ttLib import TTFont

FONTS = Path(__file__).resolve().parents[1] / "crates/app/assets/fonts"
OUT = FONTS / "more"
SOURCE = "https://raw.githubusercontent.com/notofonts/noto-cjk"
FULL = {
    "sans": (
        f"{SOURCE}/Sans2.004/Sans/OTF/Japanese/NotoSansCJKjp-Regular.otf",
        "68a3fc98800b2a27b371f2fb79991daf3633bd89309d4ffaa6946fd587f375b5",
    ),
    "serif": (
        f"{SOURCE}/Serif2.003/Serif/OTF/Japanese/NotoSerifCJKjp-Regular.otf",
        "d9854c7a8ef170b5a7932558856fd64eb8de0b007cd823fed6f9f514ad2803d3",
    ),
}
# 1つのファイルに入れる字の数。
COUNT = 400
# これより離れた字は、間に持っていない字（ハングルなど）があるので、別のファイルにする。
GAP = 1000


def is_wanted(char: int) -> bool:
    # ハングルは多く、日本語の小説にはめったに出ない。結合文字は、前の字と同じ書体に無いと正しく重ならない。
    hangul = 0x1100 <= char <= 0x11FF or 0xA960 <= char <= 0xA97F or 0xAC00 <= char <= 0xD7FF
    return not hangul and unicodedata.category(chr(char))[0] not in "CMZ"


def fetch(url: str, digest: str) -> bytes:
    with urllib.request.urlopen(url, timeout=120) as response:
        data = response.read()
    if hashlib.sha256(data).hexdigest() != digest:
        sys.exit(f"中身が違う：{url}")
    return data


def divide(chars: list[int]) -> list[list[int]]:
    parts: list[list[int]] = []
    for char in chars:
        if not parts or len(parts[-1]) == COUNT or char - parts[-1][-1] > GAP:
            parts.append([])
        parts[-1].append(char)
    return parts


def build(data: bytes, chars: list[int], name: str) -> int:
    options = subset.Options()
    options.layout_features = []
    options.drop_tables += ["GSUB", "GPOS", "GDEF", "BASE", "VORG", "vhea", "vmtx"]
    options.desubroutinize = True
    font = TTFont(io.BytesIO(data), recalcTimestamp=False)
    subsetter = subset.Subsetter(options)
    subsetter.populate(unicodes=chars)
    subsetter.subset(font)
    font["name"].names = []
    for number, value in {1: name, 2: "Regular", 4: name, 6: name}.items():
        font["name"].setName(value, number, 3, 1, 0x409)
    font["CFF "].cff.fontNames = [name]
    path = OUT / f"{name}.otf"
    font.save(path)
    return path.stat().st_size


def main() -> None:
    first = {"sans": Path(sys.argv[1]), "serif": FONTS / "NotoSerifJP-Regular.otf"}
    OUT.mkdir(exist_ok=True)
    for old in OUT.glob("more-*.otf"):
        old.unlink()
    jobs = []
    for face, (url, digest) in FULL.items():
        data = fetch(url, digest)
        have = TTFont(first[face], lazy=True).getBestCmap().keys()
        left = sorted(c for c in TTFont(io.BytesIO(data), lazy=True).getBestCmap().keys() - have if is_wanted(c))
        jobs += [(data, part, f"more-{face}-{part[0]:x}-{part[-1]:x}") for part in divide(left)]
        print(f"{face}: {len(left)}字")
    with ProcessPoolExecutor(6) as pool:
        sizes = list(pool.map(build, *zip(*jobs)))
    (OUT / "list.txt").write_text("".join(f"{name}\n" for _, _, name in jobs))
    print(f"{len(sizes)}個、合わせて {sum(sizes):,}B、いちばん大きいもの {max(sizes):,}B")


if __name__ == "__main__":
    main()
