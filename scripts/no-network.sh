#!/bin/sh
# No-network source guard. fatfish is local-only: what it captures never leaves
# the machine over the network. deny.toml bans the network crates; this guard
# covers what crate bans cannot see, in the Rust sources (everything rg finds
# as Rust, minus target/ and vendor/):
#   - std::net / tokio::net / TcpStream / TcpListener / UdpSocket /
#     ToSocketAddrs / libc::{socket,connect,sendto,getaddrinfo} / AF_INET(6),
#     banned everywhere;
#   - any string literal whose first word is curl, wget, nc, ssh or scp (bare
#     name or a path ending in it): Command::new("curl"), let t = "curl",
#     "sh" "-c" "curl ..." would bypass the crate bans by shelling out;
#   - include!/include_str!/include_bytes! and #[path]: they pull in files the
#     Rust scan does not see as written. Each must be a "path" literal,
#     relative to the file using it, that stays inside the repo and names an
#     existing file. include! and #[path] load code ("*.rs" only, scanned too
#     if under target/ or vendor/). include_str!/include_bytes! files must not
#     contain a socket API ($net) or curl/wget/nc/ssh/scp (so a doc-include
#     doctest cannot open a socket). Bare include_str/include_bytes not
#     followed by "!" and any `use` or re-export of `include` fail (skipping
#     plain `//` comment-only lines; `///` and `//!` doc comments are checked).
#
# One exception:
#   - src/journal/embed_ipc.rs and src/onboard/ipc.rs may use local-only Unix
#     domain sockets (std::os::unix::net / UnixListener / UnixStream) for the
#     keyless embedding worker and the 0600 onboard turn bridge; all IP/DNS/libc
#     socket APIs ($net) remain hard-banned there too, and Unix sockets under
#     src/ are banned outside those two files.
#
# rg runs with --no-ignore --hidden --no-config --text: ignore files, hidden
# paths, rg config, and embedded NUL bytes cannot hide a file (any NUL byte in
# a .rs file also fails outright).
#
# Accepted lexical boundaries (covered in test-supply-chain.sh):
#   - split/non-ASCII tokens inside include_str!/include_bytes! data files;
#   - symlinks pointing outside the tree (rg does not follow symlinks);
#   - bare `include` outside `use` (field/arg names or `m!(0, include)`);
#   - macro wrappers that omit a `path =` literal where the guard looks
#     (`#[$k $e "x"]`, `#[cfg_attr(all(), $k = "x")]`, `#[$a]` after other
#     separators).
#
# Offline; needs sh, rg, mktemp and rm. Run first by scripts/check.sh and by
# scripts/supply-chain.sh.
# Usage: sh scripts/no-network.sh [repo-root]   (default: this repo)
# Exit: 0 clean, 1 on any hit, 2 if rg is missing or fails.
set -eu
if [ $# -gt 0 ]; then
  cd "$1"
else
  cd "$(dirname "$0")/.."
fi
if ! command -v rg >/dev/null 2>&1; then
  echo "no-network: ripgrep (rg) is required: brew install ripgrep / apt install ripgrep" >&2
  exit 2
fi

allow_unix=src/journal/embed_ipc.rs
allow_unix_onboard=src/onboard/ipc.rs
fails=0
net='\b(std::net|tokio::net|TcpStream|TcpListener|UdpSocket|ToSocketAddrs|libc::(socket|connect|sendto|getaddrinfo)|AF_INET6?)\b'
unix_net='\b(std::os::unix::net|UnixStream|UnixListener|UnixDatagram)\b'
# A string literal whose first word is a network tool (optionally a path
# ending in it): "curl", "/usr/bin/curl -s ..", r#"wget"#. "ncat-not-nc" is
# fine. Lexical: a closing quote followed by one of these names also hits.
tool='"\s*(?:[^"\s]*/)?(?:curl|wget|nc|ssh|scp)(?:\.exe)?(?:[\s"\\]|$)'

# walk NAME RG-ARGS...: start rg over the Rust sources in the background,
# output in $tmp/NAME, exit status in $tmp/NAME.status. The walks run in
# parallel to keep guard wall time low.
tmp="$(mktemp -d)" || exit 2
trap 'wait; rm -rf "$tmp"' EXIT
walk() {
  name="$1"
  shift
  (
    status=0
    rg --no-config --text --no-ignore --hidden --no-heading --line-number \
      --color never --type rust --glob '!/target/' --glob '!/vendor/' "$@" \
      >"$tmp/$name" || status=$?
    echo "$status" >"$tmp/$name.status"
  ) &
}
walk socket -e "$net" .
walk unix_socket --glob '/src/**' --glob "!/$allow_unix" --glob "!/$allow_unix_onboard" -e "$unix_net" .
walk tool -e "$tool" .
# include!/include_str!/include_bytes! and #[path] pull in files the other
# scans do not see as written. One multi-line walk lists each as one
# "FILE:LINE:KIND ARG" line (with --replace rg misnumbers a hit that follows a
# multi-line one; see flag):
#   - include!/include_str!/include_bytes! calls (KIND: the macro name; ARG:
#     ( "path" ) with any blanks or line breaks around the literal dropped,
#     as rustfmt wraps it; any other form, the rest of the line holding "!");
#   - path (raw or not) then "=" right after "#[" or "#![" (#[path = ..]),
#     with blanks or comments in between (KIND: path; ARG: the "path"
#     literal if one follows on that line, then the rest up to a ",", "]"
#     or line end): any value but a checked literal fails;
#   - path (raw or not) then "=" after any comma (#[cfg_attr(.., path =
#     ..)]), then a string literal (raw or not) or a macro variable ($p),
#     with blanks or comments in between (KIND: path; ARG: from the literal
#     or $ up to a ",", "]" or line end). rustc takes a literal only, so
#     format!("{path}", path = p) passes, while path = "x" (not "*.rs") or
#     path = $p fails. No string or comment is parsed, so a "]" inside a
#     string, a raw-string backslash, or a quote in a comment cannot hide path;
#   - path = after !( / !{ / ![ (a macro argument list; KIND: path), same
#     string / raw / $ value rule: m!(path = "net.txt") fails;
#   - #[$ident = ..] (dynamic attribute key; no KIND, so always an unexpected
#     hit): fails closed regardless of value.
# A use (up to its ";") of include, raw (r#) or not, right after use, ::,
# { or a comma and followed by as, a comma, ";" or "}", with blanks or
# comments in between (use core::include as inc; or a re-export), has a
# walk of its own (use): inc!(..) is not spelled include!, so the name never
# gets past use. A field or argument named include is fine. So do
# include_str and include_bytes not followed by "!" (blanks aside) (bare).
# Any hit of those two fails, bar a comment-only line (see commentonly).
inc1='\b(?P<im>include(?:_str|_bytes)?)\s*!(?:\s*(?P<id>[(\[{])\s*(?P<il>"[^"\\\n]*")\s*(?P<ie>[)\]}])|(?P<ix>[^\n]*))'
# c: blanks and comments (/* */ not nested, // to the line end).
c='(?:\s|/\*(?s:.*?)\*/|//[^\n]*)*'
inc2='#\s*!?\s*\['"$c"'(?:r#)?(?P<pk>path)'"$c"'=(?P<pa>[^\S\n]*(?:"[^"\n]*")?[^\]\n,]*)'
inc3=','"$c"'(?:r#)?(?P<pc>path)'"$c"'='"$c"'(?P<pv>(?:"[^"\n]*"|r#*"|\$)[^\]\n,]*)'
inc4='!\s*[(\[{]'"$c"'(?:r#)?(?P<pm>path)'"$c"'='"$c"'(?P<pn>(?:"[^"\n]*"|r#*"|\$)[^\]\n,)}]*)'
inc5='#\s*!?\s*\['"$c"'\$[A-Za-z_][A-Za-z0-9_]*'"$c"'=(?P<pz>[^\S\n]*(?:"[^"\n]*")?[^\]\n,]*)'
walk include --only-matching --multiline \
  --replace '${im}${pk}${pc}${pm} ${id}${il}${ie}${ix}${pa}${pv}${pn}${pz}' \
  -e "$inc1" -e "$inc2" -e "$inc3" -e "$inc4" -e "$inc5" .
# --null (NUL after FILE) so commentonly can read each line safely.
walk use --null --multiline \
  -e '\buse\b(?:[^;]*?(?:::|[{,]))?'"$c"'(?:r#)?include\b'"$c"'(?:as\b|[,;}])' .
# include_str/include_bytes as a bare name: renamed by a use, re-exported, or
# passed as a token to a macro that calls it. Only NAME! is a call.
walk bare --null --multiline -e '\binclude_(?:str|bytes)\b\s*(?:[^!\s]|\z)' .
# NUL in a .rs file: fail even if no other pattern hits. --text on the walks
# above already reads past NUL; this names the file clearly.
walk nul -a -l -e '\x00' .

# walked NAME WHAT: rg exit status of walk NAME (after wait); 2 if unknown.
walked() {
  status=2
  if [ -f "$tmp/$1.status" ]; then
    read -r status <"$tmp/$1.status" || status=2
  fi
  case "$status" in
    0 | 1) ;;
    *)
      echo "no-network: rg failed (exit $status) on: $2" >&2
      exit 2
      ;;
  esac
}

# scan NAME WHAT: any match of walk NAME is a failure.
scan() {
  walked "$1" "$2"
  if [ "$status" -eq 0 ]; then
    echo "no-network: FAIL $2" >&2
    while IFS= read -r line; do echo "  $line" >&2; done <"$tmp/$1"
    fails=$((fails + 1))
  fi
}

# commentonly NAME WHAT: scan, but drop each line of a hit of --null walk
# NAME that is comment-only: a plain "//" first (blanks aside), then no '"'
# and no "*/". Such a line holds no code: it is a // comment, or a string or
# /* */ comment that does not end on that line. A doc comment (/// or //!,
# not ////) is not skipped: its ``` blocks are doctests that compile and run.
# A hit fails if any of its lines is left (rg prints every line of a multi-line
# hit).
commentonly() {
  walked "$1" "$2"
  [ "$status" -eq 0 ] || return 0
  status=0
  rg --no-config --text --no-filename --no-line-number --color never \
    --invert-match -e '^[^\x00]*\x00[0-9]+:[[:blank:]]*//(?://|[^/!"*]|\*+[^"*/]|\**$)(?:[^"*]|\*+[^"*/])*\**$' \
    -- "$tmp/$1" >"$tmp/$1.code" || status=$?
  case "$status" in
    0)
      echo "no-network: FAIL $2" >&2
      rg --no-config --text --no-filename --no-line-number --color never \
        --replace : -e '\x00' -- "$tmp/$1.code" >"$tmp/$1.show" || :
      while IFS= read -r line; do echo "  $line" >&2; done <"$tmp/$1.show"
      fails=$((fails + 1))
      ;;
    1) ;;
    *)
      echo "no-network: rg failed (exit $status) on: $2" >&2
      exit 2
      ;;
  esac
}

wait
scan socket "socket API in Rust source"
scan unix_socket "Unix socket API in src/ outside $allow_unix and $allow_unix_onboard"
scan tool "network tool in a string literal"
commentonly bare "include_str/include_bytes not called as NAME!(..) (renamed, re-exported or passed on)"
commentonly use "include macro renamed or re-exported in a use"
scan nul "NUL byte in a .rs file (rg would skip it as binary without --text)"
walked include include
# Each include!/#[path] must be a "path" literal relative to the file using
# it (no \), stay inside the repo once "." and ".." are folded, and name an
# existing file: a file generated at build time cannot be scanned.
# include! and #[path] load code: "*.rs" only. Under target/ or vendor/ (not
# scanned above) that file is scanned below. include_str!/include_bytes!
# files are scanned below for a socket API ($net) or a network tool's name
# as a word: their text is a string literal too, and a doc-include runs any
# rust fences as doctests. Pure sh per hit, then one rg per list for speed.
bad=""
data=""
code=""
# flag FILE K TEXT: add "FILE:LINE:TEXT" to $bad for the K-th include walk
# hit in FILE. Failures only: the same walk on FILE without --replace prints
# every line of a hit, each with the right line number and the hit's offset.
flag() {
  k=0
  prev=""
  line="?"
  rg --no-config --text --line-number --byte-offset --only-matching --multiline \
    --color never -e "$inc1" -e "$inc2" -e "$inc3" -e "$inc4" -e "$inc5" -- "$1" >"$tmp/lineof" || :
  while IFS=: read -r n o _; do
    [ "$o" != "$prev" ] || continue
    prev="$o"
    k=$((k + 1))
    if [ "$k" -eq "$2" ]; then
      line="$n"
      break
    fi
  done <"$tmp/lineof"
  bad="$bad  $1:$line:$3
"
}
set --
file=""
while IFS= read -r hit; do
  [ -n "$hit" ] || continue
  if [ "${hit%%:*}" = "$file" ]; then
    nth=$((nth + 1))
  else
    file="${hit%%:*}"
    nth=1
  fi
  rest="${hit#*:*:}"
  kind="${rest%% *}"
  arg="${rest#* }"
  why=""
  case "$kind" in
    include | include_str | include_bytes) text="$kind!$arg" ;;
    path) text="path = ${arg#"${arg%%[![:space:]]*}"}" ;;
    *)
      text="$kind $arg"
      why="unexpected include walk hit"
      ;;
  esac
  # The literal: after blanks, "path" for #[path]; ( [ or {, "path", then
  # only ) ] or } for a macro (the walk dropped the blanks in between).
  lit=""
  a="${arg#"${arg%%[![:space:]]*}"}"
  if [ "$kind" != path ]; then
    case "$a" in
      [\(\[{]*) a="${a#?}" ;;
      *) a="" ;;
    esac
  fi
  case "$a" in
    \"*\"*)
      lit="${a#\"}"
      tail="${lit#*\"}"
      lit="${lit%%\"*}"
      if [ "$kind" != path ]; then
        case "$tail" in [\)\]}]) ;; *) lit="" ;; esac
      fi
      ;;
  esac
  # Fold "." and ".." in DIR/lit into $t; climbing above the repo root fails.
  # (Inside an inline mod m { } block rustc resolves #[path] from DIR/m: that
  # file is a .rs in the scan unless it lands in target/ or vendor/.)
  t=""
  case "$lit" in
    "" | /* | *\\*) [ -n "$why" ] || why="not a relative \"path\" literal" ;;
    *)
      rest="${file%/*}/$lit/"
      while [ -n "$rest" ]; do
        seg="${rest%%/*}"
        rest="${rest#*/}"
        case "$seg" in
          "" | .) ;;
          ..)
            if [ -z "$t" ]; then
              [ -n "$why" ] || why="outside the repo"
              break
            fi
            case "$t" in */*) t="${t%/*}" ;; *) t="" ;; esac
            ;;
          *) t="${t:+$t/}$seg" ;;
        esac
      done
      ;;
  esac
  if [ -z "$why" ]; then
    case "$kind:$t" in
      include_*) ;;
      *:*?.rs) ;;
      *) why="loads a non-.rs file as code" ;;
    esac
  fi
  if [ -z "$why" ] && [ ! -f "$t" ]; then
    why="no such file: $t"
  fi
  if [ -z "$why" ]; then
    case "$kind:$t" in
      include_*)
        set -- "$@" "$t"
        data="$data$t	$file	$nth	$text
"
        ;;
      *:[Tt][Aa][Rr][Gg][Ee][Tt]/* | *:[Vv][Ee][Nn][Dd][Oo][Rr]/*)
        code="$code$t
"
        ;;
    esac
  fi
  if [ -n "$why" ]; then
    flag "$file" "$nth" "$text ($why)"
  fi
done <"$tmp/include"
# One rg over every include_str!/include_bytes! file: socket APIs and tool
# names (whole-file scan; no fence parsing).
if [ $# -gt 0 ]; then
  status=0
  named="$(rg --no-config --text --files-with-matches \
    -e "$net" -e '\b(curl|wget|nc|ssh|scp)\b' -- "$@")" || status=$?
  case "$status" in
    0)
      while IFS='	' read -r t file nth text; do
        case "
$named
" in
          *"
$t
"*) flag "$file" "$nth" "$text ($t has a network API or tool name)" ;;
        esac
      done <<EOF
$data
EOF
      ;;
    1) ;;
    *)
      echo "no-network: rg failed (exit $status) on: include_str!/include_bytes! files" >&2
      exit 2
      ;;
  esac
fi
# One rg over every included .rs under target/ or vendor/: no socket API or
# tool literal, and (not resolved again) no include*/#[path] of its own.
if [ -n "$code" ]; then
  set --
  while IFS= read -r t; do
    [ -z "$t" ] || set -- "$@" "$t"
  done <<EOF
$code
EOF
  status=0
  out="$(rg --no-config --text --no-heading --with-filename --line-number \
    --color never -e "$net" \
    -e "$tool" -e '\binclude(_str|_bytes)?\b' -e '\bpath\s*=' -- "$@")" ||
    status=$?
  case "$status" in
    0)
      bad="$bad$(printf '%s\n' "$out" | while IFS= read -r line; do
        echo "  $line (included from outside the scan)"
      done)
"
      ;;
    1) ;;
    *)
      echo "no-network: rg failed (exit $status) on: included target/ vendor/ files" >&2
      exit 2
      ;;
  esac
fi
if [ -n "$bad" ]; then
  echo "no-network: FAIL include!/include_str!/include_bytes!/#[path] not a checked in-tree literal, or pulling in network code or a network tool name" >&2
  printf '%s' "$bad" >&2
  fails=$((fails + 1))
fi

if [ "$fails" -ne 0 ]; then
  echo "no-network: $fails check(s) failed (fatfish never uses the network)." >&2
  exit 1
fi
echo "no-network: ok"
