# Sourced by build.sh: what QDS_BUILD_ID may be. `qds_check_build_id <value>` returns 0 for a 40-digit commit (lowercase
# hex: what a dist that is handed out carries), 0 with a line on stderr for a label (`rehearsal`, `local`: a build to try,
# which `dist-check check --ledger` and `check.mjs --expect-build-id` will not take as a build to hand out), and 1 for
# a value that cannot be written in BUILD_ID as one word (a space, a slash, a quote, more than 64 characters).
qds_check_build_id() {
    case "$1" in
        '' | *[!A-Za-z0-9._-]*)
            echo "build.sh: QDS_BUILD_ID=$1 is not a version: letters, digits, . _ - only (a commit is 40 hex digits)" >&2
            return 1
            ;;
    esac
    if [ "${#1}" -gt 64 ]; then
        echo "build.sh: QDS_BUILD_ID is longer than 64 characters" >&2
        return 1
    fi
    case "$1" in
        *[!0-9a-f]*) ;;
        *) [ "${#1}" -eq 40 ] && return 0 ;;
    esac
    echo "build.sh: QDS_BUILD_ID=$1 is not a 40-digit commit: the dist is a build to try. A dist that is handed out says which commit it is (dist-check --ledger and check.mjs --expect-build-id refuse this one)." >&2
    return 0
}
