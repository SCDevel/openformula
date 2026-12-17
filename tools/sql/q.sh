#!/usr/bin/env bash
# Run a T-SQL query against the local openformula-sql container.
# Usage: tools/sql/q.sh [-d DB] "SQL..."   (or pipe SQL on stdin)
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
DB=master
if [[ "${1:-}" == "-d" ]]; then DB="$2"; shift 2; fi
SQL="${1:-$(cat)}"
docker exec -i -e SQLCMDPASSWORD="$(cat "$ROOT/scratch/mssql.pw")" openformula-sql \
  /opt/mssql-tools18/bin/sqlcmd -C -S localhost -U sa -d "$DB" -W -s $'\t' -Q "SET NOCOUNT ON; $SQL"
