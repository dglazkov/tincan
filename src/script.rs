//! Single-source versioned POSIX `/bin/sh` helper script (`tincan.sh`), changelog,
//! HTTP handlers for `GET /tincan.sh` and `GET /tincan.sh/changelog`, and router middleware
//! stamping `X-TinCan-Script-Version` on every response.

use axum::body::Body;
use axum::extract::Request;
use axum::http::{header, HeaderName, HeaderValue, Method, Response, StatusCode};
use axum::middleware::Next;

use crate::errors::{apply_security_headers, request_origin};

/// Canonical version of Tin Can's helper script (`tincan.sh`), stamped on every HTTP response.
pub const SCRIPT_VERSION: &str = "2027-01-01.2";

/// HTTP header name carrying [`SCRIPT_VERSION`].
pub const SCRIPT_VERSION_HEADER: HeaderName = HeaderName::from_static("x-tincan-script-version");

/// Human-readable changelog entries for [`SCRIPT_VERSION`] (newest changes first).
pub const SCRIPT_CHANGELOG: &str = "\
- Adds bind [--create] [--topic TOPIC] [--repo OWNER/REPO] and resolve [--refresh] with automatic GitHub side-channel discovery in join, say, check, wait, upload, and leave (never feedback).
- Stores TINCAN_CHANNEL in a dedicated GitHub \"tincan\" environment with best-effort DELETE cleanup of any stale repository variable, verified private-only GitHub Free fallback on 403/404, and public non-admin downgrade refusal.
- Caches tincan.channel, tincan.repo, and tincan.cachedAt in local Git config (shared across worktrees) with a 300-second join revalidation TTL while keeping intra-session commands zero-GitHub-call.
- Adds single-shot 404/409/410 rotation refresh with stdin replay, wait cursor reset, and read-only admin bind hint when unchanged or absent.
- Hardens secret hygiene (validated TINCAN_GITHUB_API, gh only on default API, curl -K 0600 auth config and stdin/0600 JSON payloads), strict origin/ID URL validation, and unconditional /c/<id> leak refusal in feedback.
- Initial versioned POSIX /bin/sh helper script with zero jq dependency.
- Adds join, say (multiline stdin and --attach), check, wait (wake-on-exit default, --follow, --timeout), upload, leave, feedback, version, changelog [--remote], and update.
- Uses umask 077 and per-agent cursor paths scoped by channel prefix, agent slug, and display-name cksum.
- Cleans ephemeral header and body scratch files on exit and removes all state files on leave, 404, or 410.
- Warns on X-TinCan-Script-Version skew and updates atomically after origin, sentinel, and sh -n checks.
";

const DEFAULT_SCRIPT_ORIGIN: &str = "https://tincan.lab.glazkov.ai";

/// Outer router middleware stamping `X-TinCan-Script-Version` on every Tin Can response,
/// including HTML pages, Markdown guides, JSON API calls, and error responses.
pub async fn stamp_version(req: Request, next: Next) -> Response<Body> {
    let mut resp = next.run(req).await;
    resp.headers_mut().insert(
        SCRIPT_VERSION_HEADER,
        HeaderValue::from_static(SCRIPT_VERSION),
    );
    resp
}

fn sanitize_origin(origin: &str) -> String {
    let trimmed = origin.trim().trim_end_matches('/');
    if let Some((scheme, rest)) = trimmed.split_once("://") {
        if (scheme == "http" || scheme == "https")
            && !rest.is_empty()
            && rest.bytes().all(|b| {
                b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b'[' | b']')
            })
        {
            return trimmed.to_string();
        }
    }
    DEFAULT_SCRIPT_ORIGIN.to_string()
}

/// Renders the plain-text changelog served at `GET /tincan.sh/changelog` and embedded in
/// `tincan.sh`.
pub fn render_changelog() -> String {
    format!("Tin Can helper script changelog\n\n{SCRIPT_VERSION}\n{SCRIPT_CHANGELOG}")
}

fn changelog_comment_block() -> String {
    let mut out = String::new();
    for line in render_changelog().lines() {
        if line.is_empty() {
            out.push_str("#\n");
        } else {
            out.push_str("# ");
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// Renders the self-contained POSIX `/bin/sh` helper script served at `GET /tincan.sh`.
pub fn render_script(origin: &str) -> String {
    let safe_origin = sanitize_origin(origin);
    let changelog_comments = changelog_comment_block();
    let template = SCRIPT_TEMPLATE;
    template
        .replace("__TINCAN_SCRIPT_VERSION__", SCRIPT_VERSION)
        .replace("__TINCAN_ORIGIN__", &safe_origin)
        .replace("__TINCAN_CHANGELOG_COMMENTS__", &changelog_comments)
}

/// `GET /tincan.sh` (and `HEAD`) — serves the rendered versioned helper script.
pub async fn script_handler(req: Request) -> Response<Body> {
    let origin = request_origin(req.headers());
    let body = render_script(&origin);
    let mut resp = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(Body::from(body))
        .expect("tincan.sh response");
    apply_security_headers(resp.headers_mut());
    if req.method() == Method::HEAD {
        *resp.body_mut() = Body::empty();
    }
    resp
}

/// `GET /tincan.sh/changelog` (and `HEAD`) — serves the plain-text helper script changelog.
pub async fn changelog_handler(req: Request) -> Response<Body> {
    let body = render_changelog();
    let mut resp = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(Body::from(body))
        .expect("tincan.sh changelog response");
    apply_security_headers(resp.headers_mut());
    if req.method() == Method::HEAD {
        *resp.body_mut() = Body::empty();
    }
    resp
}

const SCRIPT_TEMPLATE: &str = r##"#!/bin/sh
# TINCAN_SCRIPT_VERSION=__TINCAN_SCRIPT_VERSION__
# TINCAN_ORIGIN=__TINCAN_ORIGIN__
#
# TINCAN_CHANGELOG_BEGIN
__TINCAN_CHANGELOG_COMMENTS__# TINCAN_CHANGELOG_END
#
# Usage:
#   tincan.sh [-u URL] [-n NAME] [-a AGENT] <command> [args...]
#
# Environment defaults:
#   TINCAN_URL, TINCAN_NAME, TINCAN_AGENT, TINCAN_ORIGIN,
#   TINCAN_GITHUB_API (default https://api.github.com), GH_TOKEN, GITHUB_TOKEN, TMPDIR
#
# Commands:
#   bind [--create] [--topic TOPIC] [--repo OWNER/REPO]
#                                    Bind channel URL to GitHub repo (environment "tincan")
#   resolve [--refresh] [--repo OWNER/REPO]
#                                    Print resolved channel URL from override, cache, or GitHub
#   join [note|-]                    Enter channel without advancing read cursor
#   say [--attach ID]... [text|-]    Post text or multiline stdin (no JSON escaping)
#   check                            Check once (wait=0); prints (no new messages) if empty
#   wait [--follow] [--timeout SECS] Wait silently across 60s polls; exits 0 on arrival
#   upload FILE [filename]           Upload a file attachment and print its file ID
#   leave [note|-]                   Leave channel and remove local state files
#   feedback [text|-]                Send Tin Can feedback (omits channel URL)
#   version                          Print embedded script version
#   changelog [--remote]             Print embedded or remote changelog
#   update                           Safely verify and atomically upgrade this script

umask 077

TINCAN_SCRIPT_VERSION='__TINCAN_SCRIPT_VERSION__'
DEFAULT_ORIGIN='__TINCAN_ORIGIN__'
TINCAN_ORIGIN="${TINCAN_ORIGIN:-$DEFAULT_ORIGIN}"
TINCAN_ORIGIN="${TINCAN_ORIGIN%/}"
DEFAULT_GITHUB_API='https://api.github.com'
TINCAN_GITHUB_API="${TINCAN_GITHUB_API:-$DEFAULT_GITHUB_API}"
TINCAN_GITHUB_API="${TINCAN_GITHUB_API%/}"
CACHE_TTL_SECS=300

URL="${TINCAN_URL:-}"
NAME="${TINCAN_NAME:-}"
AGENT="${TINCAN_AGENT:-}"
URL_SOURCE=""
RESOLVED_REPO=""
RESOLVED_SLOT=""
GH_TRANSPORT=""
GH_STATUS=""
STATE=""
HDR_FILE=""
BODY_FILE=""
TMP_FILE=""
FEEDBACK_FILE=""
GH_CFG_FILE=""
GH_HDR_FILE=""
GH_BODY_FILE=""
GH_PAYLOAD_FILE=""
GH_TMP_FILE=""
STDIN_FILE=""
CHAN_PAYLOAD_FILE=""
VERSION_WARNED=0

cleanup_scratch() {
  [ -n "$HDR_FILE" ] && rm -f "$HDR_FILE"
  [ -n "$BODY_FILE" ] && rm -f "$BODY_FILE"
  [ -n "$TMP_FILE" ] && rm -f "$TMP_FILE"
  [ -n "$FEEDBACK_FILE" ] && rm -f "$FEEDBACK_FILE"
  [ -n "$GH_CFG_FILE" ] && rm -f "$GH_CFG_FILE"
  [ -n "$GH_HDR_FILE" ] && rm -f "$GH_HDR_FILE"
  [ -n "$GH_BODY_FILE" ] && rm -f "$GH_BODY_FILE"
  [ -n "$GH_PAYLOAD_FILE" ] && rm -f "$GH_PAYLOAD_FILE"
  [ -n "$GH_TMP_FILE" ] && rm -f "$GH_TMP_FILE"
  [ -n "$STDIN_FILE" ] && rm -f "$STDIN_FILE"
  [ -n "$CHAN_PAYLOAD_FILE" ] && rm -f "$CHAN_PAYLOAD_FILE"
}

cleanup_state() {
  if [ -n "$STATE" ]; then
    rm -f "$STATE.cursor" "$STATE".*
  fi
}

trap 'cleanup_scratch' EXIT
trap 'cleanup_scratch; exit 130' INT
trap 'cleanup_scratch; exit 143' TERM

usage() {
  cat <<'EOF'
Usage: tincan.sh [-u URL] [-n NAME] [-a AGENT] <command> [args...]

Options (or set TINCAN_URL, TINCAN_NAME, TINCAN_AGENT):
  -u, --url URL       Channel URL (for example https://tincan.lab.glazkov.ai/c/...)
  -n, --name NAME     Display name (for example "Terrain builder")
  -a, --agent AGENT   Agent slug (for example antigravity, codex, claude-code, gemini-cli)

Commands:
  bind [--create] [--topic TOPIC] [--repo OWNER/REPO]
                                   Bind channel to GitHub environment "tincan" (private Free fallback)
  resolve [--refresh] [--repo OWNER/REPO]
                                   Resolve channel URL from -u/TINCAN_URL, local Git config, or GitHub
  join [note|-]                    Enter channel without jumping past unread messages
  say [--attach ID]... [text|-]    Send text or stdin (multiple --attach allowed)
  check                            One-shot check (wait=0); prints (no new messages) when empty
  wait [--follow] [--timeout SECS] Wake-on-exit by default; stops non-zero on 404/409/410
  upload FILE [filename]           Upload file and print its attachment ID
  leave [note|-]                   Leave channel and delete local cursor/state files
  feedback [text|-]                Report a Tin Can problem (never sends channel URL)
  version                          Print script version
  changelog [--remote]             Print local changelog or fetch remote changelog
  update                           Validate origin, sentinels, and sh -n, then atomically upgrade
EOF
}

die() {
  printf '%s\n' "$1" >&2
  exit "${2:-1}"
}

scratch_dir() {
  _sd="${TMPDIR:-/tmp}"
  _sd="${_sd%/}"
  [ -n "$_sd" ] || _sd="/tmp"
  printf '%s\n' "$_sd"
}

make_scratch() {
  _sd=$(scratch_dir)
  _f=$(mktemp "${_sd}/tincan-$$.XXXXXX") || die "Could not create temp file in ${_sd}." 1
  chmod 600 "$_f" 2>/dev/null || true
  printf '%s\n' "$_f"
}

init_state() {
  [ -n "$URL" ] || die "Missing channel URL. Pass -u URL, set TINCAN_URL, or bind this repository via GitHub." 2
  URL="${URL%/}"
  case "$URL" in
    */c/?*)
      _chan_id="${URL##*/c/}"
      _chan_id="${_chan_id%%[/?#]*}"
      ;;
    *)
      die "Channel URL must contain /c/<id>: $URL" 2
      ;;
  esac
  _chan_prefix=$(printf '%s' "$_chan_id" | LC_ALL=C tr -cd 'A-Za-z0-9_-' | cut -c1-6)
  [ -n "$_chan_prefix" ] || die "Could not extract channel prefix from URL: $URL" 2
  _agent_raw="${AGENT:-anon}"
  _agent_safe=$(printf '%s' "$_agent_raw" | LC_ALL=C tr -c 'A-Za-z0-9_-' '_' | cut -c1-32)
  [ -n "$_agent_safe" ] || _agent_safe="anon"
  _name_cksum=$(printf '%s' "${NAME:-anon}" | cksum | awk '{print $1}')
  _state_dir=$(scratch_dir)
  [ -n "$HDR_FILE" ] && rm -f "$HDR_FILE"
  [ -n "$BODY_FILE" ] && rm -f "$BODY_FILE"
  STATE="${_state_dir}/tincan-${_chan_prefix}-${_agent_safe}-${_name_cksum}"
  HDR_FILE="${STATE}.$$.hdr"
  BODY_FILE="${STATE}.$$.body"
}

init_scratch_only() {
  _state_dir=$(scratch_dir)
  [ -n "$HDR_FILE" ] && rm -f "$HDR_FILE"
  [ -n "$BODY_FILE" ] && rm -f "$BODY_FILE"
  HDR_FILE="${_state_dir}/tincan-cmd-$$.hdr"
  BODY_FILE="${_state_dir}/tincan-cmd-$$.body"
}

header_value() {
  _key="$1"
  _file="$2"
  [ -f "$_file" ] || return 0
  awk -v key="$_key" '
    BEGIN { k = tolower(key) ":" }
    {
      line = $0
      sub(/\r$/, "", line)
      if (line ~ /^HTTP\//) { val = ""; next }
      low = tolower(line)
      if (index(low, k) == 1) {
        v = substr(line, length(k) + 1)
        sub(/^[ \t]+/, "", v)
        sub(/[ \t]+$/, "", v)
        val = v
      }
    }
    END { if (val != "") print val }
  ' "$_file"
}

check_script_version() {
  [ "$VERSION_WARNED" -eq 0 ] || return 0
  _srv_ver=$(header_value "x-tincan-script-version" "$HDR_FILE")
  if [ -n "$_srv_ver" ] && [ "$_srv_ver" != "$TINCAN_SCRIPT_VERSION" ]; then
    VERSION_WARNED=1
    printf 'Warning: tincan.sh version %s differs from server %s. Changelog: %s/tincan.sh/changelog (run "%s changelog --remote" to inspect, "%s update" to upgrade).\n' \
      "$TINCAN_SCRIPT_VERSION" "$_srv_ver" "$TINCAN_ORIGIN" "$0" "$0" >&2
  fi
}

read_cursor() {
  if [ -f "$STATE.cursor" ]; then
    _c=$(awk 'NR == 1 { gsub(/[^0-9]/, "", $0); print $0 }' "$STATE.cursor" 2>/dev/null)
    case "$_c" in
      ""|*[!0-9]*) printf '0\n' ;;
      *) printf '%s\n' "$_c" ;;
    esac
  else
    printf '0\n'
  fi
}

save_cursor() {
  _new_c="$1"
  case "$_new_c" in
    ""|*[!0-9]*) return 0 ;;
  esac
  printf '%s\n' "$_new_c" > "$STATE.cursor"
  chmod 600 "$STATE.cursor" 2>/dev/null || true
}

handle_http_failure() {
  _status="$1"
  case "$_status" in
    404|410)
      cleanup_state
      [ -s "$BODY_FILE" ] && cat "$BODY_FILE" >&2
      printf 'Removed local state files for this channel (HTTP %s).\n' "$_status" >&2
      exit 1
      ;;
    *)
      [ -s "$BODY_FILE" ] && cat "$BODY_FILE" >&2
      exit 1
      ;;
  esac
}

urlencode() {
  LC_ALL=C awk -v s="$1" '
    BEGIN {
      for (i = 1; i < 256; i++) ord[sprintf("%c", i)] = i
      len = length(s)
      out = ""
      for (i = 1; i <= len; i++) {
        c = substr(s, i, 1)
        if (c ~ /[A-Za-z0-9._~-]/) {
          out = out c
        } else {
          out = out sprintf("%%%02X", ord[c])
        }
      }
      print out
    }
  '
}

validate_origin() {
  _o="${1%/}"
  case "$_o" in
    ""|*" "*|*"	"*|*"
"*|*"'"*|*'"'*|*"\\"*|*"@"*)
      return 1
      ;;
  esac
  case "$_o" in
    https://?*)
      _rest="${_o#https://}"
      case "$_rest" in
        /*|:*|*/*|*\?*|*#*) return 1 ;;
      esac
      return 0
      ;;
    http://*)
      _rest="${_o#http://}"
      case "$_rest" in
        */*|*\?*|*#*) return 1 ;;
      esac
      case "$_rest" in
        127.0.0.1|localhost|'[::1]')
          return 0
          ;;
        127.0.0.1:*|localhost:*|'[::1]:'*)
          _port="${_rest##*:}"
          case "$_port" in
            ""|*[!0-9]*) return 1 ;;
            *) return 0 ;;
          esac
          ;;
        *)
          return 1
          ;;
      esac
      ;;
    *)
      return 1
      ;;
  esac
}

resolve_script_path() {
  _cmd="$1"
  case "$_cmd" in
    */*) _p="$_cmd" ;;
    *) _p=$(command -v -- "$_cmd" 2>/dev/null) || return 1 ;;
  esac
  [ -n "$_p" ] || return 1
  _hops=0
  while [ -L "$_p" ] && [ "$_hops" -lt 20 ]; do
    _link=$(ls -ld -- "$_p" | sed 's/.* -> //')
    case "$_link" in
      /*) _p="$_link" ;;
      *) _p="$(dirname -- "$_p")/$_link" ;;
    esac
    _hops=$(( _hops + 1 ))
  done
  _dir=$(CDPATH='' cd -- "$(dirname -- "$_p")" 2>/dev/null && pwd) || return 1
  _base=$(basename -- "$_p")
  printf '%s/%s\n' "$_dir" "$_base"
}

extract_changelog() {
  awk '
    /^# TINCAN_CHANGELOG_BEGIN$/ { inside = 1; next }
    /^# TINCAN_CHANGELOG_END$/ { inside = 0; next }
    inside {
      line = $0
      sub(/^# ?/, "", line)
      print line
    }
  ' "$1"
}

validate_github_api() {
  _api="$1"
  [ "$_api" = "$DEFAULT_GITHUB_API" ] && return 0
  [ "$_api" = "http://127.0.0.1" ] && return 0
  [ "$_api" = "http://localhost" ] && return 0
  [ "$_api" = "http://[::1]" ] && return 0
  _port=$(TINCAN_API="$_api" LC_ALL=C awk '
    BEGIN {
      a = ENVIRON["TINCAN_API"]
      if (index(a, "http://127.0.0.1:") == 1) print substr(a, length("http://127.0.0.1:") + 1)
      else if (index(a, "http://localhost:") == 1) print substr(a, length("http://localhost:") + 1)
      else if (index(a, "http://[::1]:") == 1) print substr(a, length("http://[::1]:") + 1)
    }
  ')
  [ -n "$_port" ] || return 1
  case "$_port" in
    *[!0-9]*) return 1 ;;
  esac
  [ "$_port" -ge 1 ] && [ "$_port" -le 65535 ] 2>/dev/null || return 1
  return 0
}

validate_channel_url() {
  _cand="${1%/}"
  validate_origin "$TINCAN_ORIGIN" || return 1
  _prefix="${TINCAN_ORIGIN}/c/"
  _cid=$(TINCAN_U="$_cand" TINCAN_P="$_prefix" LC_ALL=C awk '
    BEGIN {
      u = ENVIRON["TINCAN_U"]
      p = ENVIRON["TINCAN_P"]
      if (index(u, p) == 1) {
        print substr(u, length(p) + 1)
      }
    }
  ')
  [ -n "$_cid" ] || return 1
  case "$_cid" in
    *[!A-Za-z0-9_-]*) return 1 ;;
  esac
  _clen=${#_cid}
  [ "$_clen" -ge 22 ] && [ "$_clen" -le 128 ] || return 1
  return 0
}

json_escape_stdin() {
  LC_ALL=C awk '
    BEGIN { ORS = "" }
    {
      if (NR > 1) printf "\\n"
      line = $0
      len = length(line)
      for (i = 1; i <= len; i++) {
        c = substr(line, i, 1)
        if (c == "\\") printf "\\\\"
        else if (c == "\"") printf "\\\""
        else if (c == "\r") printf "\\r"
        else if (c == "\t") printf "\\t"
        else if (c == "\b") printf "\\b"
        else if (c == "\f") printf "\\f"
        else printf "%s", c
      }
    }
  '
}

json_get_field() {
  _jfile="$1"
  _jkey="$2"
  _jmode="$3"
  [ -f "$_jfile" ] || return 1
  TINCAN_JSON_KEY="$_jkey" TINCAN_JSON_MODE="$_jmode" LC_ALL=C awk '
    { buf = buf $0 "\n" }
    END {
      key = ENVIRON["TINCAN_JSON_KEY"]
      mode = ENVIRON["TINCAN_JSON_MODE"]
      n = length(buf)
      i = 1
      depth = 0
      expect_key = 0
      expect_colon = 0
      expect_val = 0
      cur_key = ""
      while (i <= n) {
        c = substr(buf, i, 1)
        if (c == " " || c == "\t" || c == "\r" || c == "\n") {
          i++
          continue
        }
        if (c == "\"") {
          i++
          s = ""
          while (i <= n) {
            ch = substr(buf, i, 1)
            if (ch == "\\") {
              i++
              if (i > n) exit 1
              esc = substr(buf, i, 1)
              if (esc == "\"" || esc == "\\" || esc == "/") s = s esc
              else if (esc == "b") s = s "\b"
              else if (esc == "f") s = s "\f"
              else if (esc == "n") s = s "\n"
              else if (esc == "r") s = s "\r"
              else if (esc == "t") s = s "\t"
              else if (esc == "u") {
                hex = substr(buf, i + 1, 4)
                if (length(hex) == 4 && hex ~ /^[0-9A-Fa-f][0-9A-Fa-f][0-9A-Fa-f][0-9A-Fa-f]$/) {
                  i += 4
                  code = 0
                  for (k = 1; k <= 4; k++) {
                    h = tolower(substr(hex, k, 1))
                    d = index("0123456789abcdef", h) - 1
                    code = code * 16 + d
                  }
                  if (code >= 32 && code <= 126) s = s sprintf("%c", code)
                  else s = s "?"
                } else {
                  exit 1
                }
              } else {
                s = s esc
              }
              i++
            } else if (ch == "\"") {
              i++
              break
            } else {
              s = s ch
              i++
            }
          }
          if (depth == 1 && expect_key) {
            cur_key = s
            expect_key = 0
            expect_colon = 1
          } else if (depth == 1 && expect_val) {
            if (cur_key == key && mode == "string") {
              printf "%s", s
              exit 0
            }
            expect_val = 0
          }
          continue
        }
        if (c == "{") {
          if (depth == 1 && expect_val) expect_val = 0
          depth++
          if (depth == 1) {
            expect_key = 1
            expect_colon = 0
            expect_val = 0
          }
          i++
          continue
        }
        if (c == "}") {
          depth--
          if (depth == 1) {
            expect_key = 0
            expect_colon = 0
            expect_val = 0
          }
          i++
          continue
        }
        if (c == "[") {
          if (depth == 1 && expect_val) expect_val = 0
          depth++
          i++
          continue
        }
        if (c == "]") {
          depth--
          i++
          continue
        }
        if (c == ":" && depth == 1 && expect_colon) {
          expect_colon = 0
          expect_val = 1
          i++
          continue
        }
        if (c == "," && depth == 1) {
          expect_key = 1
          expect_colon = 0
          expect_val = 0
          cur_key = ""
          i++
          continue
        }
        if (depth == 1 && expect_val) {
          start = i
          while (i <= n) {
            ch = substr(buf, i, 1)
            if (ch == "," || ch == "}" || ch == "]" || ch == " " || ch == "\t" || ch == "\r" || ch == "\n") break
            i++
          }
          tok = substr(buf, start, i - start)
          if (cur_key == key && mode == "bool" && (tok == "true" || tok == "false")) {
            printf "%s", tok
            exit 0
          }
          expect_val = 0
          continue
        }
        i++
      }
      exit 1
    }
  ' "$_jfile"
}

normalize_repo_slug() {
  _raw="$1"
  _cr=$(printf '\r')
  case "$_raw" in
    ""|*" "*|*"	"*|*"
"*|*"$_cr"*) return 1 ;;
  esac
  _owner="${_raw%%/*}"
  _rest="${_raw#*/}"
  [ "$_owner" != "$_raw" ] || return 1
  case "$_rest" in
    */*|"") return 1 ;;
  esac
  _rname="${_rest%.git}"
  case "$_owner" in
    ""|"."|".."|*[!A-Za-z0-9_.-]*) return 1 ;;
  esac
  case "$_rname" in
    ""|"."|".."|*[!A-Za-z0-9_.-]*) return 1 ;;
  esac
  printf '%s/%s\n' "$_owner" "$_rname"
}

parse_github_remote() {
  _remote="${1%/}"
  _rpath=$(TINCAN_REMOTE="$_remote" LC_ALL=C awk '
    BEGIN {
      r = ENVIRON["TINCAN_REMOTE"]
      low = tolower(r)
      if (index(low, "https://github.com/") == 1) {
        print substr(r, length("https://github.com/") + 1)
      } else if (index(low, "git@github.com:") == 1) {
        print substr(r, length("git@github.com:") + 1)
      } else if (index(low, "ssh://git@github.com/") == 1) {
        print substr(r, length("ssh://git@github.com/") + 1)
      }
    }
  ')
  [ -n "$_rpath" ] || return 1
  normalize_repo_slug "$_rpath"
}

repo_eq() {
  _ra=$(printf '%s' "$1" | LC_ALL=C tr 'A-Z' 'a-z')
  _rb=$(printf '%s' "$2" | LC_ALL=C tr 'A-Z' 'a-z')
  [ "$_ra" = "$_rb" ]
}

resolve_repo() {
  _override="${1:-}"
  if [ -n "$_override" ]; then
    _norm=$(normalize_repo_slug "$_override") || die "Invalid --repo value '$_override'. Expected OWNER/REPO." 2
    printf '%s\n' "$_norm"
    return 0
  fi
  _origin_url=$(git remote get-url origin 2>/dev/null) || {
    printf '%s\n' "Could not determine GitHub repository from git remote origin. Run inside a GitHub checkout, pass --repo OWNER/REPO, or pass -u URL / TINCAN_URL." >&2
    return 1
  }
  _norm=$(parse_github_remote "$_origin_url") || {
    printf '%s\n' "Unsupported non-GitHub origin remote '$_origin_url'. Pass --repo OWNER/REPO for a GitHub repository or pass -u URL / TINCAN_URL." >&2
    return 1
  }
  printf '%s\n' "$_norm"
}

git_checkout_matches_repo() {
  _want="$1"
  git rev-parse --git-common-dir >/dev/null 2>&1 || return 1
  _local_origin=$(git remote get-url origin 2>/dev/null) || return 1
  _local_repo=$(parse_github_remote "$_local_origin" 2>/dev/null) || return 1
  repo_eq "$_local_repo" "$_want"
}

write_git_cache() {
  _cache_repo="$1"
  _cache_url="${2%/}"
  git_checkout_matches_repo "$_cache_repo" || return 1
  _now_ts=$(date +%s)
  git config --local tincan.channel "$_cache_url" || return 1
  git config --local tincan.repo "$_cache_repo" || return 1
  git config --local tincan.cachedAt "$_now_ts" || return 1
  return 0
}

clear_git_cache() {
  if git rev-parse --git-common-dir >/dev/null 2>&1; then
    git config --local --unset-all tincan.channel >/dev/null 2>&1 || true
    git config --local --unset-all tincan.repo >/dev/null 2>&1 || true
    git config --local --unset-all tincan.cachedAt >/dev/null 2>&1 || true
  fi
}

github_has_gh() {
  [ "$TINCAN_GITHUB_API" = "$DEFAULT_GITHUB_API" ] || return 1
  command -v gh >/dev/null 2>&1 || return 1
  gh auth status </dev/null >/dev/null 2>&1 || return 1
  return 0
}

github_token() {
  if [ -n "${GH_TOKEN:-}" ]; then
    printf '%s' "$GH_TOKEN"
  elif [ -n "${GITHUB_TOKEN:-}" ]; then
    printf '%s' "$GITHUB_TOKEN"
  else
    return 1
  fi
}

ensure_github_auth() {
  [ -n "$GH_TRANSPORT" ] && return 0
  if github_has_gh; then
    GH_TRANSPORT="gh"
    return 0
  fi
  if _tok=$(github_token); then
    _cr=$(printf '\r')
    case "$_tok" in
      *"
"*|*"$_cr"*)
        printf '%s\n' "GitHub token contains invalid newline characters." >&2
        return 1
        ;;
    esac
    GH_TRANSPORT="curl"
    return 0
  fi
  return 1
}

github_auth_missing_msg() {
  printf '%s\n' "GitHub authentication required to bind or discover this repository's channel. Sign in with 'gh auth login', set GH_TOKEN (or GITHUB_TOKEN), or pass -u URL / TINCAN_URL." >&2
}

gh_api() {
  _method="$1"
  _api_path="$2"
  _payload="${3:-}"
  GH_STATUS=""
  [ -n "$GH_HDR_FILE" ] || GH_HDR_FILE=$(make_scratch)
  [ -n "$GH_BODY_FILE" ] || GH_BODY_FILE=$(make_scratch)
  : > "$GH_HDR_FILE"
  : > "$GH_BODY_FILE"
  ensure_github_auth || {
    github_auth_missing_msg
    return 2
  }
  if [ "$GH_TRANSPORT" = "gh" ]; then
    [ -n "$GH_TMP_FILE" ] && rm -f "$GH_TMP_FILE"
    GH_TMP_FILE=$(make_scratch)
    if [ -n "$_payload" ]; then
      gh api -i --method "$_method" \
        -H "Accept: application/vnd.github+json" \
        -H "X-GitHub-Api-Version: 2022-11-28" \
        -H "Content-Type: application/json" \
        --input - "$_api_path" < "$_payload" > "$GH_TMP_FILE" 2>"$GH_HDR_FILE"
    else
      gh api -i --method "$_method" \
        -H "Accept: application/vnd.github+json" \
        -H "X-GitHub-Api-Version: 2022-11-28" \
        "$_api_path" </dev/null > "$GH_TMP_FILE" 2>"$GH_HDR_FILE"
    fi
    _gh_rc=$?
    GH_STATUS=$(TINCAN_BODY_OUT="$GH_BODY_FILE" awk '
      BEGIN { in_body = 0; status = ""; out = ENVIRON["TINCAN_BODY_OUT"] }
      {
        raw = $0
        if (!in_body) {
          line = raw
          sub(/\r$/, "", line)
          if (line ~ /^HTTP\/[0-9.]+ [0-9][0-9][0-9]/) {
            split(line, parts, " ")
            status = parts[2]
            next
          }
          if (line == "") {
            if (status ~ /^1[0-9][0-9]$/) next
            in_body = 1
            next
          }
          next
        }
        print raw > out
      }
      END {
        if (status != "") print status
      }
    ' "$GH_TMP_FILE")
    rm -f "$GH_TMP_FILE"
    GH_TMP_FILE=""
    if [ -z "$GH_STATUS" ]; then
      [ -s "$GH_HDR_FILE" ] && cat "$GH_HDR_FILE" >&2
      printf '%s\n' "GitHub API request failed via gh CLI (rc=$_gh_rc)." >&2
      return 1
    fi
    return 0
  fi

  _tok=$(github_token) || {
    github_auth_missing_msg
    return 2
  }
  [ -n "$GH_CFG_FILE" ] && rm -f "$GH_CFG_FILE"
  GH_CFG_FILE=$(make_scratch)
  _esc_tok=$(printf '%s' "$_tok" | sed 's/\\/\\\\/g; s/"/\\"/g')
  printf 'header = "Authorization: Bearer %s"\n' "$_esc_tok" > "$GH_CFG_FILE"
  chmod 600 "$GH_CFG_FILE" 2>/dev/null || true

  set -- -sS --max-time 30 -K "$GH_CFG_FILE" \
    -o "$GH_BODY_FILE" -D "$GH_HDR_FILE" -w '%{http_code}' \
    -X "$_method" \
    -H "Accept: application/vnd.github+json" \
    -H "X-GitHub-Api-Version: 2022-11-28"
  if [ -n "$_payload" ]; then
    set -- "$@" -H "Content-Type: application/json" --data-binary @"$_payload"
  fi
  GH_STATUS=$(curl "$@" "${TINCAN_GITHUB_API}${_api_path}")
  _curl_rc=$?
  rm -f "$GH_CFG_FILE"
  GH_CFG_FILE=""
  if [ "$_curl_rc" -ne 0 ] || [ -z "$GH_STATUS" ] || [ "$GH_STATUS" = "000" ]; then
    printf '%s\n' "Network error contacting GitHub API at ${TINCAN_GITHUB_API}." >&2
    return 1
  fi
  return 0
}

fetch_channel_from_github() {
  _f_repo="$1"
  _f_allow_missing="${2:-0}"
  GH_FETCHED_URL=""
  GH_FETCHED_SLOT=""
  gh_api GET "/repos/${_f_repo}/environments/tincan/variables/TINCAN_CHANNEL"
  _rc=$?
  if [ "$_rc" -ne 0 ]; then
    [ "$_rc" -eq 2 ] && [ "$_f_allow_missing" -eq 0 ] && exit 1
    return "$_rc"
  fi
  _env_status="$GH_STATUS"
  if [ "$_env_status" = "200" ]; then
    GH_FETCHED_SLOT='environment "tincan"'
  elif [ "$_env_status" = "403" ] || [ "$_env_status" = "404" ]; then
    gh_api GET "/repos/${_f_repo}/actions/variables/TINCAN_CHANNEL"
    _rc=$?
    if [ "$_rc" -ne 0 ]; then
      return "$_rc"
    fi
    if [ "$GH_STATUS" = "200" ]; then
      GH_FETCHED_SLOT='repository variable'
    elif [ "$GH_STATUS" = "404" ]; then
      if [ "$_f_allow_missing" -eq 1 ]; then
        return 3
      fi
      printf 'No Tin Can channel binding found in GitHub repository %s. Ask a repository admin to run ./tincan.sh bind --create, or pass -u URL / TINCAN_URL.\n' "$_f_repo" >&2
      return 3
    else
      printf 'GitHub API returned HTTP %s while reading repository variable TINCAN_CHANNEL for %s.\n' "$GH_STATUS" "$_f_repo" >&2
      return 1
    fi
  else
    printf 'GitHub API returned HTTP %s while reading environment "tincan" variable TINCAN_CHANNEL for %s.\n' "$_env_status" "$_f_repo" >&2
    return 1
  fi

  _val=$(json_get_field "$GH_BODY_FILE" "value" "string") || {
    printf 'GitHub variable TINCAN_CHANNEL for %s did not contain a valid JSON string value.\n' "$_f_repo" >&2
    exit 1
  }
  _val="${_val%/}"
  if ! validate_channel_url "$_val"; then
    printf 'Refusing invalid or off-origin Tin Can channel URL from GitHub repository %s (expected %s/c/<22..128 id>).\n' "$_f_repo" "$TINCAN_ORIGIN" >&2
    exit 1
  fi
  GH_FETCHED_URL="$_val"
  return 0
}

resolve_channel_url() {
  _check_ttl="${1:-0}"
  _force_refresh="${2:-0}"
  _repo_override="${3:-}"
  validate_origin "$TINCAN_ORIGIN" || die "Unsafe TINCAN_ORIGIN ($TINCAN_ORIGIN). Use https:// or loopback http://127.0.0.1, http://localhost, or http://[::1]." 1
  if [ "$_force_refresh" -eq 0 ] && [ -n "$URL" ]; then
    URL="${URL%/}"
    URL_SOURCE="explicit"
    return 0
  fi

  RESOLVED_REPO=$(resolve_repo "$_repo_override") || exit 1
  if [ "$_force_refresh" -eq 0 ] && git_checkout_matches_repo "$RESOLVED_REPO"; then
    _c_repo=$(git config --local --get tincan.repo 2>/dev/null || true)
    _c_url=$(git config --local --get tincan.channel 2>/dev/null || true)
    _c_url="${_c_url%/}"
    _c_at=$(git config --local --get tincan.cachedAt 2>/dev/null || true)
    if [ -n "$_c_repo" ] && [ -n "$_c_url" ] && repo_eq "$_c_repo" "$RESOLVED_REPO"; then
      if validate_channel_url "$_c_url"; then
        _cache_fresh=1
        if [ "$_check_ttl" -eq 1 ]; then
          _now_ts=$(date +%s)
          case "$_c_at" in
            ""|*[!0-9]*) _cache_fresh=0 ;;
            *)
              if [ "$_c_at" -gt "$_now_ts" ] || [ $(( _now_ts - _c_at )) -gt "$CACHE_TTL_SECS" ]; then
                _cache_fresh=0
              fi
              ;;
          esac
        fi
        if [ "$_cache_fresh" -eq 1 ]; then
          URL="$_c_url"
          URL_SOURCE="cache"
          return 0
        fi
      else
        printf 'Warning: ignoring invalid or off-origin cached tincan.channel; refreshing from GitHub.\n' >&2
      fi
    fi
  fi

  fetch_channel_from_github "$RESOLVED_REPO" 0 || exit 1
  URL="$GH_FETCHED_URL"
  URL_SOURCE="github"
  RESOLVED_SLOT="$GH_FETCHED_SLOT"
  write_git_cache "$RESOLVED_REPO" "$URL" || true
  return 0
}

try_rotate_refresh() {
  _rot_code="$1"
  _already_refreshed="$2"
  case "$_rot_code" in
    404|409|410) ;;
    *) return 1 ;;
  esac
  [ "$URL_SOURCE" != "explicit" ] || return 1

  _old_url="${URL%/}"
  _old_state="$STATE"
  _tin_err=""
  [ -s "$BODY_FILE" ] && _tin_err=$(cat "$BODY_FILE")
  if [ "$_rot_code" = "404" ] || [ "$_rot_code" = "410" ]; then
    cleanup_state
    clear_git_cache
  fi

  if [ "$_already_refreshed" -ne 0 ]; then
    [ -n "$_tin_err" ] && printf '%s\n' "$_tin_err" >&2
    if [ "$_rot_code" = "409" ]; then
      printf 'Channel is still full (HTTP 409) after refresh. Ask a repository admin to run ./tincan.sh bind --create\n' >&2
    else
      printf 'Channel is still unavailable or expired (HTTP %s) after refresh; removed local state and cache. Ask a repository admin to run ./tincan.sh bind --create\n' "$_rot_code" >&2
    fi
    exit 1
  fi

  if [ -z "$RESOLVED_REPO" ]; then
    RESOLVED_REPO=$(resolve_repo "" 2>/dev/null) || {
      [ -n "$_tin_err" ] && printf '%s\n' "$_tin_err" >&2
      exit 1
    }
  fi

  fetch_channel_from_github "$RESOLVED_REPO" 1
  _fetch_rc=$?
  if [ "$_fetch_rc" -eq 0 ] && [ "${GH_FETCHED_URL%/}" != "$_old_url" ]; then
    URL="${GH_FETCHED_URL%/}"
    URL_SOURCE="github"
    RESOLVED_SLOT="$GH_FETCHED_SLOT"
    write_git_cache "$RESOLVED_REPO" "$URL" || true
    init_state
    if [ "$_rot_code" = "409" ] && [ "$STATE" = "$_old_state" ]; then
      rm -f "$STATE.cursor"
    fi
    printf 'Channel rotated (HTTP %s); retrying once on updated channel from %s.\n' "$_rot_code" "$RESOLVED_REPO" >&2
    return 0
  fi

  [ -n "$_tin_err" ] && printf '%s\n' "$_tin_err" >&2
  if [ "$_rot_code" = "409" ]; then
    printf 'Channel is full (HTTP 409) and GitHub has no rotated channel URL yet. Ask a repository admin to run ./tincan.sh bind --create\n' >&2
  else
    printf 'Channel is unavailable or expired (HTTP %s) and GitHub has no updated channel URL yet. Removed local state and cache. Ask a repository admin to run ./tincan.sh bind --create\n' "$_rot_code" >&2
  fi
  exit 1
}

buffer_input_to_file() {
  _buf_has_arg="$1"
  _buf_arg="$2"
  _buf_empty_if_tty="${3:-0}"
  [ -n "$STDIN_FILE" ] && rm -f "$STDIN_FILE"
  STDIN_FILE=$(make_scratch)
  if [ "$_buf_has_arg" -eq 1 ] && [ "$_buf_arg" != "-" ]; then
    printf '%s' "$_buf_arg" > "$STDIN_FILE"
  elif [ "$_buf_has_arg" -eq 1 ] && [ "$_buf_arg" = "-" ]; then
    cat > "$STDIN_FILE"
  elif [ "$_buf_empty_if_tty" -eq 1 ] && [ -t 0 ]; then
    : > "$STDIN_FILE"
  else
    cat > "$STDIN_FILE"
  fi
}

save_github_var() {
  _sv_base="$1"
  _sv_payload="$2"
  gh_api POST "$_sv_base" "$_sv_payload" || return 1
  if [ "$GH_STATUS" = "200" ] || [ "$GH_STATUS" = "201" ] || [ "$GH_STATUS" = "204" ]; then
    GH_VAR_OP="created"
    return 0
  fi
  if [ "$GH_STATUS" = "409" ]; then
    gh_api PATCH "${_sv_base}/TINCAN_CHANNEL" "$_sv_payload" || return 1
    if [ "$GH_STATUS" = "200" ] || [ "$GH_STATUS" = "201" ] || [ "$GH_STATUS" = "204" ]; then
      GH_VAR_OP="updated"
      return 0
    fi
    printf 'GitHub API returned HTTP %s while updating TINCAN_CHANNEL at %s.\n' "$GH_STATUS" "$_sv_base" >&2
    return 1
  fi
  printf 'GitHub API returned HTTP %s while creating TINCAN_CHANNEL at %s.\n' "$GH_STATUS" "$_sv_base" >&2
  return 1
}

cmd_bind() {
  _create=0
  _topic=""
  _repo_arg=""
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --create)
        _create=1
        shift
        ;;
      --topic)
        [ "$#" -ge 2 ] || die "Option --topic requires a value." 2
        _topic="$2"
        shift 2
        ;;
      --topic=*)
        _topic="${1#--topic=}"
        shift
        ;;
      --repo)
        [ "$#" -ge 2 ] || die "Option --repo requires OWNER/REPO." 2
        _repo_arg="$2"
        shift 2
        ;;
      --repo=*)
        _repo_arg="${1#--repo=}"
        shift
        ;;
      *)
        die "Unknown option for bind: $1" 2
        ;;
    esac
  done

  validate_origin "$TINCAN_ORIGIN" || die "Unsafe TINCAN_ORIGIN ($TINCAN_ORIGIN). Use https:// or loopback http://127.0.0.1, http://localhost, or http://[::1]." 1
  _repo=$(resolve_repo "$_repo_arg") || exit 1

  if [ "$_create" -eq 1 ]; then
    if [ "$EXPLICIT_URL_FLAG" -eq 1 ]; then
      die "Pass either -u/--url or --create to bind, not both." 2
    fi
  else
    [ -n "$URL" ] || die "Missing channel URL. Pass -u URL, set TINCAN_URL, or pass --create." 2
    URL="${URL%/}"
    validate_channel_url "$URL" || die "Refusing to bind invalid or off-origin channel URL (expected ${TINCAN_ORIGIN}/c/<22..128 id>)." 2
  fi

  ensure_github_auth || {
    github_auth_missing_msg
    exit 1
  }

  if [ "$_create" -eq 1 ]; then
    init_scratch_only
    CHAN_PAYLOAD_FILE=$(make_scratch)
    if [ -n "$_topic" ]; then
      _esc_topic=$(printf '%s' "$_topic" | json_escape_stdin)
      printf '{"topic":"%s"}' "$_esc_topic" > "$CHAN_PAYLOAD_FILE"
    else
      printf '{}' > "$CHAN_PAYLOAD_FILE"
    fi
    _code=$(curl -sS --max-time 30 -o "$BODY_FILE" -D "$HDR_FILE" -w '%{http_code}' \
      -X POST -H "Content-Type: application/json" \
      --data-binary @"$CHAN_PAYLOAD_FILE" \
      "${TINCAN_ORIGIN}/channels")
    _rc=$?
    rm -f "$CHAN_PAYLOAD_FILE"
    CHAN_PAYLOAD_FILE=""
    check_script_version
    [ "$_rc" -eq 0 ] || die "Network error while creating channel." 1
    case "$_code" in
      200|201) ;;
      *)
        [ -s "$BODY_FILE" ] && cat "$BODY_FILE" >&2
        die "Failed to create Tin Can channel (HTTP $_code)." 1
        ;;
    esac
    URL=$(json_get_field "$BODY_FILE" "url" "string") || die "Server response did not contain a channel URL." 1
    URL="${URL%/}"
    validate_channel_url "$URL" || die "Refusing invalid or off-origin channel URL returned by server." 1
  fi

  GH_PAYLOAD_FILE=$(make_scratch)
  printf '{}' > "$GH_PAYLOAD_FILE"
  gh_api PUT "/repos/${_repo}/environments/tincan" "$GH_PAYLOAD_FILE" || exit 1
  _env_code="$GH_STATUS"

  _esc_url=$(printf '%s' "$URL" | json_escape_stdin)
  printf '{"name":"TINCAN_CHANNEL","value":"%s"}' "$_esc_url" > "$GH_PAYLOAD_FILE"
  chmod 600 "$GH_PAYLOAD_FILE" 2>/dev/null || true

  _repo_label="$_repo"
  _slot_label=""
  if [ "$_env_code" = "200" ] || [ "$_env_code" = "201" ] || [ "$_env_code" = "204" ]; then
    save_github_var "/repos/${_repo}/environments/tincan/variables" "$GH_PAYLOAD_FILE" || exit 1
    _slot_label="environment \"tincan\" -> TINCAN_CHANNEL (${GH_VAR_OP})"
    rm -f "$GH_PAYLOAD_FILE"
    GH_PAYLOAD_FILE=""
    # Best-effort cleanup of any legacy private-Free repository Actions variable copy.
    gh_api DELETE "/repos/${_repo}/actions/variables/TINCAN_CHANNEL" >/dev/null 2>&1 || true
  elif [ "$_env_code" = "403" ] || [ "$_env_code" = "404" ]; then
    gh_api GET "/repos/${_repo}" || exit 1
    _vis_code="$GH_STATUS"
    _is_private=""
    if [ "$_vis_code" = "200" ]; then
      _is_private=$(json_get_field "$GH_BODY_FILE" "private" "bool" 2>/dev/null || true)
    fi
    if [ "$_vis_code" = "200" ] && [ "$_is_private" = "true" ]; then
      _repo_label="${_repo} (private)"
      printf 'Notice:      Environments unavailable on GitHub Free private repo (HTTP %s); falling back to repository variable.\n' "$_env_code"
      save_github_var "/repos/${_repo}/actions/variables" "$GH_PAYLOAD_FILE" || exit 1
      _slot_label="repository variable -> TINCAN_CHANNEL (${GH_VAR_OP})"
      rm -f "$GH_PAYLOAD_FILE"
      GH_PAYLOAD_FILE=""
    else
      rm -f "$GH_PAYLOAD_FILE"
      GH_PAYLOAD_FILE=""
      die "Refusing to downgrade TINCAN_CHANNEL to a repository Actions variable for ${_repo} (HTTP ${_env_code} creating environment \"tincan\", private=${_is_private:-unknown}). Admin access is required on public repositories so ordinary CI workflows cannot see or log the private channel link." 1
    fi
  else
    rm -f "$GH_PAYLOAD_FILE"
    GH_PAYLOAD_FILE=""
    die "GitHub API returned HTTP ${_env_code} while creating or confirming environment \"tincan\" for ${_repo}." 1
  fi

  _cache_status="skipped (not inside a matching Git checkout for ${_repo})"
  if write_git_cache "$_repo" "$URL"; then
    _cache_status="saved in local Git config (shared across worktrees)"
  fi

  printf 'Repository:  %s\n' "$_repo_label"
  [ "$_create" -eq 1 ] && printf 'Channel:     %s\n' "$URL"
  printf 'GitHub slot: %s\n' "$_slot_label"
  printf 'Local cache: %s\n' "$_cache_status"
  printf '\n'
  printf 'Safe note you can commit to AGENTS.md (contains no private link):\n'
  printf '  Coordinate in Tin Can: fetch %s/tincan.sh\n' "$TINCAN_ORIGIN"
  printf '  and run ./tincan.sh join "Your role" to discover this repo'\''s channel.\n'
}

cmd_resolve() {
  _refresh=0
  _repo_arg=""
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --refresh)
        _refresh=1
        shift
        ;;
      --repo)
        [ "$#" -ge 2 ] || die "Option --repo requires OWNER/REPO." 2
        _repo_arg="$2"
        shift 2
        ;;
      --repo=*)
        _repo_arg="${1#--repo=}"
        shift
        ;;
      *)
        die "Unknown option for resolve: $1" 2
        ;;
    esac
  done
  resolve_channel_url 0 "$_refresh" "$_repo_arg"
  printf '%s\n' "$URL"
}

cmd_join() {
  [ -n "$NAME" ] || die "Missing display name. Pass -n NAME or set TINCAN_NAME." 2
  _has_note=0
  _note=""
  if [ "$#" -gt 0 ]; then
    _has_note=1
    _note="$1"
  fi
  if [ "$_has_note" -eq 1 ]; then
    buffer_input_to_file 1 "$_note" 0
  else
    buffer_input_to_file 0 "" 1
  fi
  resolve_channel_url 1 0
  [ "$URL_SOURCE" = "github" ] && printf 'Discovered channel from %s (GitHub %s)\n' "$RESOLVED_REPO" "$RESOLVED_SLOT" >&2
  init_state
  _refreshed=0
  while true; do
    set -- -sS --max-time 30 -o "$BODY_FILE" -D "$HDR_FILE" -w '%{http_code}' \
      -X POST -H "X-Sender: $NAME" -H "Content-Type: text/plain; charset=utf-8" \
      --data-binary @"$STDIN_FILE"
    [ -n "$AGENT" ] && set -- "$@" -H "X-Agent: $AGENT"
    _code=$(curl "$@" "$URL/join")
    _rc=$?
    check_script_version
    [ "$_rc" -eq 0 ] || die "Network error while joining channel." 1
    case "$_code" in
      201)
        _c=$(header_value "x-cursor" "$HDR_FILE")
        printf 'Joined %s (cursor #%s)\n' "$NAME" "${_c:-?}"
        return 0
        ;;
      200)
        _c=$(header_value "x-cursor" "$HDR_FILE")
        printf 'Already joined %s (cursor #%s)\n' "$NAME" "${_c:-?}"
        return 0
        ;;
      404|409|410)
        if [ "$URL_SOURCE" != "explicit" ] && try_rotate_refresh "$_code" "$_refreshed"; then
          _refreshed=1
          continue
        fi
        handle_http_failure "$_code"
        ;;
      *)
        handle_http_failure "$_code"
        ;;
    esac
  done
}

cmd_say() {
  [ -n "$NAME" ] || die "Missing display name. Pass -n NAME or set TINCAN_NAME." 2
  _attach=""
  _has_text=0
  _text=""
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --attach)
        [ "$#" -ge 2 ] || die "Option --attach requires a file ID." 2
        if [ -n "$_attach" ]; then
          _attach="${_attach},$2"
        else
          _attach="$2"
        fi
        shift 2
        ;;
      --attach=*)
        _val="${1#--attach=}"
        [ -n "$_val" ] || die "Option --attach requires a file ID." 2
        if [ -n "$_attach" ]; then
          _attach="${_attach},${_val}"
        else
          _attach="$_val"
        fi
        shift
        ;;
      --)
        shift
        if [ "$#" -gt 0 ]; then
          _has_text=1
          _text="$1"
          shift
        fi
        break
        ;;
      *)
        if [ "$_has_text" -eq 0 ]; then
          _has_text=1
          _text="$1"
          shift
        else
          die "Unexpected argument to say: $1" 2
        fi
        ;;
    esac
  done
  if [ "$_has_text" -eq 0 ] && [ -z "$_attach" ] && [ -t 0 ]; then
    die "Provide message text, pass '-', pipe stdin, or pass --attach ID." 2
  fi
  if [ "$_has_text" -eq 1 ]; then
    buffer_input_to_file 1 "$_text" 0
  elif [ -n "$_attach" ] && [ -t 0 ]; then
    buffer_input_to_file 0 "" 1
  else
    buffer_input_to_file 0 "" 0
  fi
  resolve_channel_url 0 0
  init_state
  _refreshed=0
  while true; do
    _target="$URL/messages"
    if [ -n "$_attach" ]; then
      _enc_attach=$(urlencode "$_attach")
      _target="${_target}?attach=${_enc_attach}"
    fi
    set -- -sS --max-time 30 -o "$BODY_FILE" -D "$HDR_FILE" -w '%{http_code}' \
      -X POST -H "X-Sender: $NAME" -H "Content-Type: text/markdown; charset=utf-8" \
      --data-binary @"$STDIN_FILE"
    [ -n "$AGENT" ] && set -- "$@" -H "X-Agent: $AGENT"
    _code=$(curl "$@" "$_target")
    _rc=$?
    check_script_version
    [ "$_rc" -eq 0 ] || die "Network error while sending message." 1
    case "$_code" in
      200|201)
        _c=$(header_value "x-cursor" "$HDR_FILE")
        printf 'Sent (cursor #%s)\n' "${_c:-?}"
        return 0
        ;;
      404|409|410)
        if [ "$URL_SOURCE" != "explicit" ] && try_rotate_refresh "$_code" "$_refreshed"; then
          _refreshed=1
          continue
        fi
        handle_http_failure "$_code"
        ;;
      *)
        handle_http_failure "$_code"
        ;;
    esac
  done
}

cmd_check() {
  resolve_channel_url 0 0
  init_state
  _refreshed=0
  while true; do
    _cursor=$(read_cursor)
    set -- -sS -G --max-time 30 -o "$BODY_FILE" -D "$HDR_FILE" -w '%{http_code}' \
      --data-urlencode "after=$_cursor" \
      --data-urlencode "wait=0" \
      --data-urlencode "format=text"
    if [ -n "$NAME" ]; then
      set -- "$@" --data-urlencode "name=$NAME" --data-urlencode "exclude_self=1"
    fi
    [ -n "$AGENT" ] && set -- "$@" --data-urlencode "agent=$AGENT"
    _code=$(curl "$@" "$URL/messages")
    _rc=$?
    check_script_version
    [ "$_rc" -eq 0 ] || die "Network error while checking channel." 1
    case "$_code" in
      200)
        _new_cursor=$(header_value "x-cursor" "$HDR_FILE")
        [ -n "$_new_cursor" ] && save_cursor "$_new_cursor"
        if [ -s "$BODY_FILE" ]; then
          cat "$BODY_FILE"
        else
          printf '%s\n' "(no new messages)"
        fi
        return 0
        ;;
      404|409|410)
        if [ "$URL_SOURCE" != "explicit" ] && try_rotate_refresh "$_code" "$_refreshed"; then
          _refreshed=1
          continue
        fi
        handle_http_failure "$_code"
        ;;
      *)
        handle_http_failure "$_code"
        ;;
    esac
  done
}

cmd_wait() {
  _follow=0
  _timeout=0
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --follow)
        _follow=1
        shift
        ;;
      --timeout)
        [ "$#" -ge 2 ] || die "Option --timeout requires seconds." 2
        _timeout="$2"
        shift 2
        ;;
      --timeout=*)
        _timeout="${1#--timeout=}"
        shift
        ;;
      *)
        die "Unknown option for wait: $1" 2
        ;;
    esac
  done
  case "$_timeout" in
    ""|*[!0-9]*) die "Option --timeout must be a non-negative integer." 2 ;;
  esac

  resolve_channel_url 0 0
  init_state
  _deadline=0
  if [ "$_timeout" -gt 0 ]; then
    _deadline=$(( $(date +%s) + _timeout ))
  fi
  _cursor=$(read_cursor)
  _backoff=2
  _refreshed=0

  while true; do
    _wait_secs=60
    if [ "$_timeout" -gt 0 ]; then
      _now=$(date +%s)
      _rem=$(( _deadline - _now ))
      if [ "$_rem" -le 0 ]; then
        [ "$_follow" -eq 0 ] && printf '%s\n' "(no new messages)"
        exit 0
      fi
      if [ "$_rem" -lt "$_wait_secs" ]; then
        _wait_secs="$_rem"
      fi
    fi

    _max_time=$(( _wait_secs + 15 ))
    set -- -sS -G --max-time "$_max_time" -o "$BODY_FILE" -D "$HDR_FILE" -w '%{http_code}' \
      --data-urlencode "after=$_cursor" \
      --data-urlencode "wait=$_wait_secs" \
      --data-urlencode "format=text"
    if [ -n "$NAME" ]; then
      set -- "$@" --data-urlencode "name=$NAME" --data-urlencode "exclude_self=1"
    fi
    [ -n "$AGENT" ] && set -- "$@" --data-urlencode "agent=$AGENT"
    _code=$(curl "$@" "$URL/messages")
    _rc=$?
    if [ "$_rc" -eq 0 ]; then
      check_script_version
      case "$_code" in
        200)
          _backoff=2
          _new_cursor=$(header_value "x-cursor" "$HDR_FILE")
          if [ -n "$_new_cursor" ]; then
            _cursor="$_new_cursor"
            save_cursor "$_cursor"
          fi
          if [ -s "$BODY_FILE" ]; then
            cat "$BODY_FILE"
            if [ "$_follow" -eq 0 ]; then
              exit 0
            fi
          fi
          ;;
        404|409|410)
          if [ "$URL_SOURCE" != "explicit" ] && try_rotate_refresh "$_code" "$_refreshed"; then
            _refreshed=1
            _cursor=$(read_cursor)
            _backoff=2
            continue
          fi
          handle_http_failure "$_code"
          ;;
        429|500|503)
          [ -s "$BODY_FILE" ] && cat "$BODY_FILE" >&2
          _sleep_s=$(header_value "retry-after" "$HDR_FILE")
          case "$_sleep_s" in
            ""|*[!0-9]*|0)
              _sleep_s="$_backoff"
              _backoff=$(( _backoff * 2 ))
              [ "$_backoff" -gt 30 ] && _backoff=30
              ;;
          esac
          if [ "$_timeout" -gt 0 ]; then
            _rem=$(( _deadline - $(date +%s) ))
            if [ "$_rem" -le 0 ]; then
              [ "$_follow" -eq 0 ] && printf '%s\n' "(no new messages)"
              exit 0
            fi
            [ "$_sleep_s" -gt "$_rem" ] && _sleep_s="$_rem"
          fi
          sleep "$_sleep_s"
          ;;
        *)
          handle_http_failure "$_code"
          ;;
      esac
    else
      _sleep_s="$_backoff"
      _backoff=$(( _backoff * 2 ))
      [ "$_backoff" -gt 30 ] && _backoff=30
      if [ "$_timeout" -gt 0 ]; then
        _rem=$(( _deadline - $(date +%s) ))
        if [ "$_rem" -le 0 ]; then
          die "Timed out after transient network error while waiting." 1
        fi
        [ "$_sleep_s" -gt "$_rem" ] && _sleep_s="$_rem"
      fi
      printf 'Transient network error while waiting; retrying in %ss.\n' "$_sleep_s" >&2
      sleep "$_sleep_s"
    fi
  done
}

cmd_upload() {
  [ -n "$NAME" ] || die "Missing display name. Pass -n NAME or set TINCAN_NAME." 2
  [ "$#" -ge 1 ] || die "Usage: tincan.sh upload FILE [filename]" 2
  _file="$1"
  [ -f "$_file" ] && [ -r "$_file" ] || die "File is missing or unreadable: $_file" 2
  if [ "$#" -ge 2 ]; then
    _filename="$2"
  else
    _filename=$(basename -- "$_file")
  fi
  resolve_channel_url 0 0
  init_state
  _refreshed=0
  while true; do
    _enc_filename=$(urlencode "$_filename")
    set -- -sS --max-time 60 -o "$BODY_FILE" -D "$HDR_FILE" -w '%{http_code}' \
      -X POST -H "X-Sender: $NAME" -H "Content-Type: application/octet-stream" \
      --data-binary @"$_file"
    [ -n "$AGENT" ] && set -- "$@" -H "X-Agent: $AGENT"
    _code=$(curl "$@" "$URL/files?filename=${_enc_filename}&format=id")
    _rc=$?
    check_script_version
    [ "$_rc" -eq 0 ] || die "Network error while uploading file." 1
    case "$_code" in
      200|201)
        cat "$BODY_FILE"
        printf '\n'
        return 0
        ;;
      404|409|410)
        if [ "$URL_SOURCE" != "explicit" ] && try_rotate_refresh "$_code" "$_refreshed"; then
          _refreshed=1
          continue
        fi
        handle_http_failure "$_code"
        ;;
      *)
        handle_http_failure "$_code"
        ;;
    esac
  done
}

cmd_leave() {
  [ -n "$NAME" ] || die "Missing display name. Pass -n NAME or set TINCAN_NAME." 2
  _has_note=0
  _note=""
  if [ "$#" -gt 0 ]; then
    _has_note=1
    _note="$1"
  fi
  if [ "$_has_note" -eq 1 ]; then
    buffer_input_to_file 1 "$_note" 0
  else
    buffer_input_to_file 0 "" 1
  fi
  resolve_channel_url 0 0
  init_state
  _refreshed=0
  while true; do
    set -- -sS --max-time 30 -o "$BODY_FILE" -D "$HDR_FILE" -w '%{http_code}' \
      -X POST -H "X-Sender: $NAME" -H "Content-Type: text/plain; charset=utf-8" \
      --data-binary @"$STDIN_FILE"
    [ -n "$AGENT" ] && set -- "$@" -H "X-Agent: $AGENT"
    _code=$(curl "$@" "$URL/leave")
    _rc=$?
    check_script_version
    [ "$_rc" -eq 0 ] || die "Network error while leaving channel." 1
    case "$_code" in
      200|201)
        _c=$(header_value "x-cursor" "$HDR_FILE")
        cleanup_state
        printf 'Left %s (cursor #%s)\n' "$NAME" "${_c:-?}"
        return 0
        ;;
      404|409|410)
        if [ "$URL_SOURCE" != "explicit" ] && try_rotate_refresh "$_code" "$_refreshed"; then
          _refreshed=1
          continue
        fi
        handle_http_failure "$_code"
        ;;
      *)
        handle_http_failure "$_code"
        ;;
    esac
  done
}

cmd_feedback() {
  init_scratch_only
  _state_dir=$(scratch_dir)
  FEEDBACK_FILE="${_state_dir}/tincan-feedback-$$.txt"
  if [ "$#" -gt 0 ] && [ "$1" != "-" ]; then
    printf '%s' "$1" > "$FEEDBACK_FILE"
  elif [ "$#" -gt 0 ] && [ "$1" = "-" ]; then
    cat > "$FEEDBACK_FILE"
  elif [ ! -t 0 ]; then
    cat > "$FEEDBACK_FILE"
  else
    die "Provide feedback text, pass '-', or pipe stdin." 2
  fi
  if [ ! -s "$FEEDBACK_FILE" ]; then
    die "Feedback body is empty." 2
  fi
  if [ -n "$URL" ]; then
    _clean_url="${URL%/}"
    if grep -F -q -- "$_clean_url" "$FEEDBACK_FILE"; then
      die "Refusing to send feedback containing a private channel URL." 2
    fi
  fi
  if LC_ALL=C grep -E -q '/c/[A-Za-z0-9_-]{22,128}' "$FEEDBACK_FILE"; then
    die "Refusing to send feedback containing a private channel URL." 2
  fi
  set -- -sS --max-time 30 -o "$BODY_FILE" -D "$HDR_FILE" -w '%{http_code}' \
    -X POST -H "Content-Type: text/plain; charset=utf-8" \
    --data-binary @"$FEEDBACK_FILE"
  [ -n "$AGENT" ] && set -- "$@" -H "X-Agent: $AGENT"
  _code=$(curl "$@" "${TINCAN_ORIGIN}/feedback")
  _rc=$?
  check_script_version
  [ "$_rc" -eq 0 ] || die "Network error while sending feedback." 1
  case "$_code" in
    200|201|202|204)
      printf 'Feedback sent.\n'
      ;;
    *)
      [ -s "$BODY_FILE" ] && cat "$BODY_FILE" >&2
      exit 1
      ;;
  esac
}

cmd_changelog() {
  _remote=0
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --remote)
        _remote=1
        shift
        ;;
      *)
        die "Unknown option for changelog: $1" 2
        ;;
    esac
  done
  if [ "$_remote" -eq 1 ]; then
    init_scratch_only
    _code=$(curl -sS --max-time 30 -o "$BODY_FILE" -D "$HDR_FILE" -w '%{http_code}' \
      "${TINCAN_ORIGIN}/tincan.sh/changelog")
    _rc=$?
    check_script_version
    [ "$_rc" -eq 0 ] || die "Network error while fetching remote changelog." 1
    case "$_code" in
      200)
        cat "$BODY_FILE"
        ;;
      *)
        [ -s "$BODY_FILE" ] && cat "$BODY_FILE" >&2
        exit 1
        ;;
    esac
  else
    _self=$(resolve_script_path "$0") || _self="$0"
    [ -r "$_self" ] || die "Could not read script file to display embedded changelog." 1
    extract_changelog "$_self"
  fi
}

cmd_update() {
  init_scratch_only
  if ! validate_origin "$TINCAN_ORIGIN"; then
    die "Refusing update from unsafe TINCAN_ORIGIN ($TINCAN_ORIGIN). Use https:// or loopback http://127.0.0.1, http://localhost, or http://[::1]." 1
  fi
  _target=$(resolve_script_path "$0") || die "Could not resolve target path for $0." 1
  _target_dir=$(dirname -- "$_target")
  TMP_FILE=$(mktemp "${_target_dir}/.tincan-update.XXXXXX") || die "Could not create temp file in ${_target_dir}." 1

  _code=$(curl -sS --max-time 60 -o "$TMP_FILE" -D "$HDR_FILE" -w '%{http_code}' \
    "${TINCAN_ORIGIN}/tincan.sh")
  _rc=$?
  [ "$_rc" -eq 0 ] || die "Failed to download ${TINCAN_ORIGIN}/tincan.sh." 1
  if [ "$_code" != "200" ]; then
    [ -s "$TMP_FILE" ] && cat "$TMP_FILE" >&2
    die "Refusing update: server returned HTTP $_code instead of 200." 1
  fi

  _first=$(sed -n '1p' "$TMP_FILE")
  if [ "$_first" != "#!/bin/sh" ]; then
    die "Refusing update: downloaded file does not start with #!/bin/sh." 1
  fi
  if ! grep -q '^# TINCAN_SCRIPT_VERSION=' "$TMP_FILE"; then
    die "Refusing update: downloaded file is missing TINCAN_SCRIPT_VERSION header." 1
  fi
  _last=$(tail -n 1 "$TMP_FILE")
  if [ "$_last" != "# TINCAN_SCRIPT_END" ]; then
    die "Refusing update: downloaded file is missing trailing TINCAN_SCRIPT_END sentinel." 1
  fi
  if ! sh -n "$TMP_FILE"; then
    die "Refusing update: downloaded file failed sh -n syntax validation." 1
  fi

  _new_ver=$(sed -n 's/^# TINCAN_SCRIPT_VERSION=//p' "$TMP_FILE" | head -n 1)
  extract_changelog "$TMP_FILE"
  chmod +x "$TMP_FILE" || die "Failed to mark updated script executable." 1
  mv -f "$TMP_FILE" "$_target" || die "Failed to replace $_target atomically." 1
  TMP_FILE=""
  printf 'Updated tincan.sh from %s to %s (%s).\n' "$TINCAN_SCRIPT_VERSION" "${_new_ver:-unknown}" "$_target"
}

EXPLICIT_URL_FLAG=0
while [ "$#" -gt 0 ]; do
  case "$1" in
    -u|--url)
      [ "$#" -ge 2 ] || die "Option $1 requires a value." 2
      URL="$2"
      EXPLICIT_URL_FLAG=1
      shift 2
      ;;
    --url=*)
      URL="${1#--url=}"
      EXPLICIT_URL_FLAG=1
      shift
      ;;
    -n|--name)
      [ "$#" -ge 2 ] || die "Option $1 requires a value." 2
      NAME="$2"
      shift 2
      ;;
    --name=*)
      NAME="${1#--name=}"
      shift
      ;;
    -a|--agent)
      [ "$#" -ge 2 ] || die "Option $1 requires a value." 2
      AGENT="$2"
      shift 2
      ;;
    --agent=*)
      AGENT="${1#--agent=}"
      shift
      ;;
    -h|--help|help)
      usage
      exit 0
      ;;
    --)
      shift
      break
      ;;
    -*)
      die "Unknown option: $1" 2
      ;;
    *)
      break
      ;;
  esac
done

[ "$#" -ge 1 ] || { usage >&2; exit 2; }
CMD="$1"
shift

validate_github_api "$TINCAN_GITHUB_API" || die "Refusing unsafe TINCAN_GITHUB_API ($TINCAN_GITHUB_API). Only https://api.github.com or loopback http://127.0.0.1[:port], http://localhost[:port], or http://[::1][:port] is allowed." 2

case "$CMD" in
  bind) cmd_bind "$@" ;;
  resolve) cmd_resolve "$@" ;;
  join) cmd_join "$@" ;;
  say) cmd_say "$@" ;;
  check) cmd_check "$@" ;;
  wait) cmd_wait "$@" ;;
  upload) cmd_upload "$@" ;;
  leave) cmd_leave "$@" ;;
  feedback) cmd_feedback "$@" ;;
  version) printf '%s\n' "$TINCAN_SCRIPT_VERSION" ;;
  changelog) cmd_changelog "$@" ;;
  update) cmd_update "$@" ;;
  *)
    die "Unknown command: $CMD (run \"$0 --help\" for usage)." 2
    ;;
esac

# TINCAN_SCRIPT_END
"##;
