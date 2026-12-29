#!/bin/sh
# Pack QnapAgent ARM64 static binary into a QNAP QPKG inside alpine:3.20 using official QDK.
set -eu

APP_VERSION="${APP_VERSION:?APP_VERSION must be set}"
BIN_PATH="${BIN_PATH:-/work/target/aarch64-unknown-linux-musl/release/qnap-agent}"
OUT_DIR="${OUT_DIR:-/work/dist-qpkg}"

apk add --no-cache \
  bash git tar gzip bzip2 xz file coreutils diffutils rsync findutils grep sed gawk \
  gcc musl-dev python3 py3-pillow rsvg-convert

# Ensure all hardcoded paths expected by QNAP QDK qbuild exist on Alpine
for pair in \
  "/bin/bash:$(command -v bash || true)" \
  "/bin/cat:$(command -v cat || true)" \
  "/bin/chmod:$(command -v chmod || true)" \
  "/bin/cp:$(command -v cp || true)" \
  "/bin/cut:$(command -v cut || true)" \
  "/bin/dd:$(command -v dd || true)" \
  "/bin/echo:$(command -v echo || true)" \
  "/bin/grep:$(command -v grep || true)" \
  "/bin/gunzip:$(command -v gunzip || true)" \
  "/bin/gzip:$(command -v gzip || true)" \
  "/bin/ls:$(command -v ls || true)" \
  "/bin/mkdir:$(command -v mkdir || true)" \
  "/bin/mv:$(command -v mv || true)" \
  "/bin/rm:$(command -v rm || true)" \
  "/bin/sed:$(command -v sed || true)" \
  "/bin/tar:$(command -v tar || true)" \
  "/bin/uname:$(command -v uname || true)" \
  "/usr/bin/basename:$(command -v basename || true)" \
  "/usr/bin/bunzip2:$(command -v bunzip2 || true)" \
  "/usr/bin/expr:$(command -v expr || true)" \
  "/usr/bin/hexdump:$(command -v hexdump || true)" \
  "/usr/bin/rsync:$(command -v rsync || true)" \
  "/usr/bin/tail:$(command -v tail || true)" \
  "/usr/bin/whoami:$(command -v whoami || true)"; do
  dst="${pair%%:*}"
  src="${pair#*:}"
  if [ ! -e "$dst" ] && [ -n "$src" ]; then
    ln -s "$src" "$dst"
  fi
done

if [ ! -d /opt/QDK ]; then
  git clone --depth 1 https://github.com/qnap-dev/QDK.git /opt/QDK
fi
chmod +x /opt/QDK/shared/bin/qbuild

# Build and install QDK's native qpkg_encrypt checksum tool for non-QTS hosts
gcc -O2 -o /bin/qpkg_encrypt /opt/QDK/src/qpkg_encrypt.c
chmod 755 /bin/qpkg_encrypt

# qbuild reads /etc/config/qdk.conf first; without it, QDK's bundled shared/qdk.conf
# rewrites QDK_PATH based on `pwd` and breaks template lookup outside the QDK tree.
mkdir -p /etc/config
printf 'QDK_VERSION=2.5.4\nQDK_PATH=/opt/QDK/shared\n' > /etc/config/qdk.conf

STAGE=/tmp/qpkg-stage
rm -rf "$STAGE" "$OUT_DIR"
mkdir -p "$STAGE/shared" "$STAGE/icons" "$STAGE/arm_64" "$OUT_DIR"

cp /work/.github/qpkg/qpkg.cfg "$STAGE/qpkg.cfg"
sed -i "s|^QPKG_VER=.*|QPKG_VER=\"${APP_VERSION}\"|" "$STAGE/qpkg.cfg"
grep -qx "QPKG_VER=\"${APP_VERSION}\"" "$STAGE/qpkg.cfg"
echo "Staged qpkg.cfg QPKG_VER=${APP_VERSION}"

cp /work/.github/qpkg/package_routines "$STAGE/package_routines"
cp /work/.github/qpkg/shared/QnapAgent.sh "$STAGE/shared/QnapAgent.sh"
chmod 755 "$STAGE/shared/QnapAgent.sh"

cp "$BIN_PATH" "$STAGE/arm_64/qnap-agent"
chmod 755 "$STAGE/arm_64/qnap-agent"

# Render 3 GIF89a icons following QDK naming conventions:
#   QnapAgent.gif (64x64), QnapAgent_80.gif (80x80), QnapAgent_gray.gif (64x64 grayscale)
rsvg-convert -w 64 -h 64 /work/.github/qpkg/icon.svg -o /tmp/icon64.png
rsvg-convert -w 80 -h 80 /work/.github/qpkg/icon.svg -o /tmp/icon80.png

python3 - <<'PYEOF'
from PIL import Image

def save_clean_gif(im_rgba, out_path, grayscale=False):
    alpha = im_rgba.getchannel("A")
    base = im_rgba.convert("L").convert("RGB") if grayscale else im_rgba.convert("RGB")
    quantized = base.quantize(colors=255, method=Image.Quantize.FASTOCTREE, dither=Image.Dither.NONE)
    transparent_mask = alpha.point(lambda a: 255 if a < 128 else 0)
    quantized.paste(255, transparent_mask)
    quantized.save(out_path, format="GIF", transparency=255, disposal=2)

im64 = Image.open("/tmp/icon64.png").convert("RGBA")
im80 = Image.open("/tmp/icon80.png").convert("RGBA")

save_clean_gif(im64, "/tmp/qpkg-stage/icons/QnapAgent.gif", grayscale=False)
save_clean_gif(im80, "/tmp/qpkg-stage/icons/QnapAgent_80.gif", grayscale=False)
save_clean_gif(im64, "/tmp/qpkg-stage/icons/QnapAgent_gray.gif", grayscale=True)

for name in ("QnapAgent.gif", "QnapAgent_80.gif", "QnapAgent_gray.gif"):
    with open(f"/tmp/qpkg-stage/icons/{name}", "rb") as f:
        hdr = f.read(6)
        assert hdr in (b"GIF89a", b"GIF87a"), f"Invalid GIF header for {name}: {hdr}"
print("Generated & verified 3 GIF89a QPKG icons.")
PYEOF

cd "$STAGE"
QDK_PATH=/opt/QDK/shared /opt/QDK/shared/bin/qbuild -v --build-arch arm_64 --build-dir "$OUT_DIR"

python3 - <<'PYEOF'
import glob, hashlib, os

out_dir = os.environ.get("OUT_DIR", "/work/dist-qpkg")
qpkgs = sorted(glob.glob(os.path.join(out_dir, "*.qpkg")))
assert len(qpkgs) >= 1, f"No .qpkg produced in {out_dir}"

sums_path = os.path.join(out_dir, "SHA256SUMS.txt")
with open(sums_path, "w") as sums:
    for qp in qpkgs:
        with open(qp, "rb") as f:
            data = f.read()
        tail = data[-64:]
        assert b"QNAPQPKG" in tail, f"Missing QNAPQPKG footer in {qp}"
        digest = hashlib.sha256(data).hexdigest()
        sums.write(f"{digest}  {os.path.basename(qp)}\n")
        print(f"Verified {os.path.basename(qp)} ({len(data)} bytes) sha256={digest}")
PYEOF
