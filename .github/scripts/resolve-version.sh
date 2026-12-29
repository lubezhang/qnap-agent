#!/bin/sh
# Resolve unified 3-part SemVer (x.y.z) for QnapAgent QPKG builds.
#
# Priority:
#   1. Explicit INPUT_VERSION (workflow_dispatch `version` input)
#   2. Tag push (GITHUB_REF_TYPE=tag with GITHUB_REF_NAME=vx.y.z)
#   3. Semantic bump from latest `vx.y.z` git tag (or Cargo.toml if higher):
#        - BREAKING CHANGE / `<type>!:` -> bump MAJOR (x+1.0.0)
#        - `feat:` / `feat(scope):`     -> bump MINOR (x.y+1.0)
#        - `fix:` / other commits       -> bump PATCH (x.y.z+1)
#      Optional INPUT_BUMP=major|minor|patch forces the corresponding segment.
#      Re-running CI on a commit already tagged with the latest `vx.y.z` keeps that version.
set -eu

INPUT_VERSION="${INPUT_VERSION:-}"
INPUT_BUMP="${INPUT_BUMP:-auto}"
GITHUB_REF_TYPE="${GITHUB_REF_TYPE:-}"
GITHUB_REF_NAME="${GITHUB_REF_NAME:-}"
CARGO_TOML="${CARGO_TOML:-Cargo.toml}"

is_semver3() {
  printf '%s\n' "$1" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$'
}

# Compare two x.y.z versions; outputs -1, 0, or 1
semver_cmp() {
  awk -v a="$1" -v b="$2" 'BEGIN {
    split(a, pa, "."); split(b, pb, ".");
    for (i = 1; i <= 3; i++) {
      va = pa[i] + 0; vb = pb[i] + 0;
      if (va < vb) { print -1; exit }
      if (va > vb) { print 1; exit }
    }
    print 0
  }'
}

bump_semver() {
  base="$1"
  level="$2"
  awk -v v="$base" -v lvl="$level" 'BEGIN {
    split(v, p, ".");
    maj = p[1] + 0; min = p[2] + 0; pat = p[3] + 0;
    if (lvl == "major") {
      printf "%d.0.0\n", maj + 1;
    } else if (lvl == "minor") {
      printf "%d.%d.0\n", maj, min + 1;
    } else if (lvl == "patch") {
      printf "%d.%d.%d\n", maj, min, pat + 1;
    } else {
      printf "%d.%d.%d\n", maj, min, pat;
    }
  }'
}

detect_bump_from_commits() {
  range="$1"
  if [ -n "$range" ]; then
    subjects="$(git log --no-merges --format='%s' "$range" 2>/dev/null || true)"
    bodies="$(git log --no-merges --format='%b' "$range" 2>/dev/null || true)"
  else
    subjects="$(git log -n 1 --format='%s' HEAD 2>/dev/null || true)"
    bodies="$(git log -n 1 --format='%b' HEAD 2>/dev/null || true)"
  fi

  # 1. Breaking change -> major (x+1.0.0)
  if printf '%s\n' "$subjects" | grep -Eiq '^[a-z]+(\([^)]*\))?!:' || \
     printf '%s\n' "$bodies" | grep -Eq '^BREAKING[ -]CHANGE:'; then
    printf '%s\n' "major"
    return
  fi

  # 2. New feature (`feat:` / `feat(scope):`) -> minor (x.y+1.0)
  if printf '%s\n' "$subjects" | grep -Eiq '^feat(\([^)]*\))?:'; then
    printf '%s\n' "minor"
    return
  fi

  # 3. Bug fix (`fix:`) or other maintenance commits -> patch (x.y.z+1)
  printf '%s\n' "patch"
}

resolve_version() {
  if [ -n "$INPUT_VERSION" ]; then
    printf '%s\n' "${INPUT_VERSION#v}"
    return
  fi

  if [ "$GITHUB_REF_TYPE" = "tag" ] && [ -n "$GITHUB_REF_NAME" ]; then
    printf '%s\n' "${GITHUB_REF_NAME#v}"
    return
  fi

  cargo_ver="0.1.0"
  if [ -f "$CARGO_TOML" ]; then
    parsed="$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$CARGO_TOML" | head -n 1)"
    if is_semver3 "$parsed"; then
      cargo_ver="$parsed"
    fi
  fi

  # Find highest strict 3-part vX.Y.Z tag reachable/present in repo
  latest_ver="$(
    git tag -l 'v*' 2>/dev/null \
      | sed -n 's/^v\([0-9][0-9]*\.[0-9][0-9]*\.[0-9][0-9]*\)$/\1/p' \
      | sort -t. -k1,1n -k2,2n -k3,3n \
      | tail -n 1
  )"

  if [ -z "$latest_ver" ]; then
    # No prior release tag yet
    case "$INPUT_BUMP" in
      major|minor|patch)
        bump_semver "$cargo_ver" "$INPUT_BUMP"
        return
        ;;
      *)
        printf '%s\n' "$cargo_ver"
        return
        ;;
    esac
  fi

  # If Cargo.toml was intentionally bumped above the latest tag, honor it directly
  if [ "$(semver_cmp "$cargo_ver" "$latest_ver")" -gt 0 ]; then
    case "$INPUT_BUMP" in
      major|minor|patch)
        bump_semver "$cargo_ver" "$INPUT_BUMP"
        return
        ;;
      *)
        printf '%s\n' "$cargo_ver"
        return
        ;;
    esac
  fi

  latest_tag="v${latest_ver}"
  head_sha="$(git rev-parse HEAD 2>/dev/null || true)"
  tag_sha="$(git rev-parse "${latest_tag}^{commit}" 2>/dev/null || true)"

  # Determine bump level
  case "$INPUT_BUMP" in
    major|minor|patch)
      bump_semver "$latest_ver" "$INPUT_BUMP"
      return
      ;;
    auto|"")
      # Re-running workflow on the exact commit already tagged as latest release keeps version stable
      if [ -n "$head_sha" ] && [ "$head_sha" = "$tag_sha" ]; then
        printf '%s\n' "$latest_ver"
        return
      fi

      if git merge-base --is-ancestor "$latest_tag" HEAD 2>/dev/null; then
        level="$(detect_bump_from_commits "${latest_tag}..HEAD")"
      else
        level="$(detect_bump_from_commits "")"
      fi
      bump_semver "$latest_ver" "$level"
      return
      ;;
    *)
      printf 'ERROR: Invalid INPUT_BUMP "%s" (expected auto|major|minor|patch)\n' "$INPUT_BUMP" >&2
      exit 1
      ;;
  esac
}

VER="$(resolve_version)"

if ! is_semver3 "$VER"; then
  printf 'ERROR: Version must follow strict 3-part semver x.y.z, got: %s\n' "$VER" >&2
  exit 1
fi

if [ "${#VER}" -gt 10 ]; then
  printf 'ERROR: QPKG_VER exceeds QDK 10-char footer limit: %s (%d chars)\n' "$VER" "${#VER}" >&2
  exit 1
fi

printf '%s\n' "$VER"
