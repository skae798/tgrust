#!/usr/bin/env bash
set -euo pipefail

if (( $# != 1 )) || [[ ! -r $1 ]]; then
    printf '%s\n' 'Usage: check-ui-test-log.sh LOG' >&2
    exit 2
fi
# A panic in a detached GLib future can leave libtest's exit status successful.
# Keep stderr in the log and reject that false green independently of test count.
if grep -Eq '^thread .*panicked at|^fatal runtime error:' "$1"; then
    printf '%s\n' 'Unexpected Rust panic in UI test output.' >&2
    exit 1
fi
# Native GTK/GLib criticals can also leave libtest successful. Treat their
# severity as a failed UI run while retaining ordinary software-renderer warnings.
if grep -Eq '(^|[[:space:]])[[:alnum:]_-]+-CRITICAL([[:space:]]|:)' "$1"; then
    printf '%s\n' 'Unexpected native critical diagnostic in UI test output.' >&2
    exit 1
fi
if ! grep -Eq '^running [1-9][0-9]* tests?$' "$1"; then
    printf '%s\n' 'No runnable UI tests matched the selected filters.' >&2
    exit 2
fi
