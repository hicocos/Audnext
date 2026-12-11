#!/bin/sh
set -eu

case "${1:-help}" in
    psql)
        shift
        export PSQL_HISTORY=/dev/null
        exec psql -X -w -v ON_ERROR_STOP=1 "$@"
        ;;
    add-library)
        shift
        if [ "$#" -eq 2 ]; then
            set -- "$@" /srv/audiobook/library
        fi
        exec /opt/audiobook/bin/audiobook-api add-library "$@"
        ;;
    bootstrap-user|admin-enrollment|account-reset|register-root)
        exec /opt/audiobook/bin/audiobook-api "$@"
        ;;
    help)
        cat <<'EOF'
Usage: docker compose run --rm admin COMMAND

  bootstrap-user USERNAME [--operator]              Read the password from stdin
  admin-enrollment USERNAME                         Issue an administrator enrollment code
  account-reset USERNAME                            Issue a password reset code
  add-library USERNAME DISPLAY_NAME [PATH]           Add a book library and register its source
  register-root LIBRARY_ID PATH [--trust-local-moves]
  psql [ARGS...]                                    Connect as the database owner
EOF
        ;;
    *)
        printf '%s\n' 'Unknown admin command. Use admin help for usage.' >&2
        exit 2
        ;;
esac
