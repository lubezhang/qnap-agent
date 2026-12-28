#!/bin/sh
# Pack QnapAgent ARM64 static binary into a QNAP QPKG inside alpine:3.20 using official QDK.
set -eu

APP_VERSION="${APP_VERSION:?APP_VERSION must be set}"
BIN_PATH="${BIN_PATH:-/work/target/aarch64-unknown-linux-musl/release/qnap-agent}"
OUT_DIR="${OUT_DIR:-/work/dist-qpkg}"

apk add --no-cache \
  bash git tar gzip xz file coreutils diffutils rsync findutils sed gawk \
  python3 py3-pillow rsvg-convert

# Ensure hardcoded paths expected by QNAP QDK qbuild exist on Alpine
for pair in \
  "/bin/cut:$(command -v cut)" \
  "/bin/tar:$(command -v tar)" \
  "/bin/sed:$(command -v sed)" \
  "/bin/cp:$(command -v cp)" \
  "/bin/ls:$(command -v ls)" \
  "/bin/rm:$(command -v rm)" \
  "/bin/cat:$(command -v cat)" \
  "/bin/dd:$(command -v dd)" \
  "/usr/bin/expr:$(command -v expr)"; do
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
printf 'QDK_PATH=/opt/QDK/shared\n' > /etc/qdk.conf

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

im64 = Image.open("/tmp/icon64.png").convert("RGBA")
im80 = Image.open("/tmp/icon80.png").convert("RGBA")
im64_gray = im64.convert("LA").convert("RGBA")

im64.save("/tmp/qpkg-stage/icons/QnapAgent.gif", format="GIF")
im80.save("/tmp/qpkg-stage/icons/QnapAgent_80.gif", format="GIF")
im64_gray.save("/tmp/qpkg-stage/icons/QnapAgent_gray.gif", format="GIF")

for name in ("QnapAgent.gif", "QnapAgent_80.gif", "QnapAgent_gray.gif"):
    with open(f"/tmp/qpkg-stage/icons/{name}", "rb") as f:
        hdr = f.read(6)
        assert hdr in (b"GIF89a", b"GIF87a"), f"Invalid GIF header for {name}: {hdr}"
print("Generated & verified 3 GIF89a QPKG icons.")
PYEOF

cd "$STAGE"
QDK_PATH=/opt/QDK/shared /opt/QDK/shared/bin/qbuild --build-arch arm_64 --build-dir "$OUT_DIR"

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
