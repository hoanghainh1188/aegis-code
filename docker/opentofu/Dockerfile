# Sandbox for the OpenTofu profile (ADR 0021, #759, profiles/opentofu.toml):
# the gate runs each step in a fresh container of this image with
# --network none, as the host user, with the job's tree at /work. The fetch
# step (`tofu init -backend=false`) fills `.terraform` through the egress
# proxy; `aegis-tofu-check` then validates, scans and plans offline. No
# cloud CLI and no credentials: the plan uses dummy ones and never refreshes.
#
#   docker build -t aegis-sandbox-opentofu docker/opentofu
FROM python:3.12-slim

RUN apt-get update \
 && apt-get install -y --no-install-recommends git ca-certificates curl \
 && rm -rf /var/lib/apt/lists/*

# OpenTofu, a pinned release checked against its published SHA-256 (the
# version CI's profile tests run).
ARG TOFU_VERSION=1.10.7
ARG TARGETARCH
RUN set -eu; \
    arch="${TARGETARCH:-$(dpkg --print-architecture)}"; \
    case "$arch" in \
      amd64) sum=765a7374aeafcad15fe8da5359de76ce11ba0fd3cb6c2dc85d3b390e6362cae5 ;; \
      arm64) sum=cfde76d660cbaa7b7b1ad1dab02fe99085f2fc7a2d2e7f9fd2ff4167358d52c0 ;; \
      *) echo "no OpenTofu for $arch" >&2; exit 1 ;; \
    esac; \
    tarball="tofu_${TOFU_VERSION}_linux_${arch}.tar.gz"; \
    curl --retry 6 --retry-delay 5 --retry-all-errors -fsSL -o "/tmp/$tarball" \
      "https://github.com/opentofu/opentofu/releases/download/v${TOFU_VERSION}/$tarball"; \
    echo "$sum  /tmp/$tarball" | sha256sum -c -; \
    tar -xzf "/tmp/$tarball" -C /usr/local/bin tofu; \
    rm "/tmp/$tarball"; \
    tofu version

# Checkov in its own virtualenv, pinned as in CI (#746).
RUN python -m venv /opt/checkov \
 && /opt/checkov/bin/pip install --no-cache-dir checkov==3.4.3 \
 && ln -s /opt/checkov/bin/checkov /usr/local/bin/checkov \
 && checkov --version

COPY aegis-tofu-check /usr/local/bin/aegis-tofu-check

RUN mkdir -p /home/aegis && chmod -R a+rwX /home/aegis
# No instance metadata, no telemetry, no update checks; Checkov downloads
# nothing (the check also passes --skip-download).
ENV HOME=/home/aegis \
    AWS_EC2_METADATA_DISABLED=true \
    CHECKPOINT_DISABLE=1 \
    TF_IN_AUTOMATION=1 \
    BC_SKIP_MAPPING=TRUE \
    PIP_NO_INDEX=1
WORKDIR /work
