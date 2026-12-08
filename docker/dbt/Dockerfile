# Sandbox for a dbt project (#764, ADR 0022 Decision 6): the Python
# profile's image with dbt and its DuckDB and PostgreSQL adapters, for a
# repo that pins none in a lockfile. Set it as the repo's `image`; the gate
# runs each step in a fresh container with --network none and supplies its
# own offline `profiles.yml` (DBT_PROFILES_DIR), DuckDB under the project's
# `target/` or a PostgreSQL sidecar (ADR 0013). A repo with its own
# `.venv` from `uv sync --frozen` still wins: /work/.venv/bin comes first
# on PATH.
#
#   docker build -t aegis-sandbox-python docker/python
#   docker build -t aegis-sandbox-dbt docker/dbt
ARG BASE=aegis-sandbox-python
FROM ${BASE}

# The base image sets PIP_NO_INDEX=1 for the sandbox; this build fetches.
RUN PIP_NO_INDEX=0 pip install --no-cache-dir \
      dbt-core==1.12.8 dbt-duckdb==1.11.1 dbt-postgres==1.11.0 \
 && dbt --version

# dbt writes no telemetry id or usage stats from the sandbox; the gate
# sets the same for every command (#738).
ENV DO_NOT_TRACK=1 \
    DBT_SEND_ANONYMOUS_USAGE_STATS=false
