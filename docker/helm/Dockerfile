# Sandbox for the Helm profile (ADR 0021, #759, profiles/helm.toml): the
# gate runs each step in a fresh container of this image with
# --network none, as the host user, with the job's tree at /work.
# `aegis-helm-check` lints, renders, validates and scans the charts offline:
# kubeconform reads the Kubernetes schemas baked in below, never the
# network. No cluster, no kubectl, no credentials.
#
#   docker build -t aegis-sandbox-helm docker/helm
FROM python:3.12-slim

RUN apt-get update \
 && apt-get install -y --no-install-recommends git ca-certificates curl \
 && rm -rf /var/lib/apt/lists/*

# Helm and kubeconform, pinned releases checked against their published
# SHA-256 (Helm: the version CI lints the server's own chart with).
ARG HELM_VERSION=4.3.1
ARG KUBECONFORM_VERSION=0.8.0
ARG TARGETARCH
RUN set -eu; \
    arch="${TARGETARCH:-$(dpkg --print-architecture)}"; \
    case "$arch" in \
      amd64) helm_sum=0403a88ae20913d11b10a2467b50087721fea7581736da6b9d3992f5357fe54b; \
             kc_sum=9bc2bffbf71f261128533edaf912153948b7ff238f9a531ae6d34466ec287883 ;; \
      arm64) helm_sum=8cf8f66ecbc252ac8f7f06cca68aba88508ddfde3a6a34feb1678ad1694b4f88; \
             kc_sum=1f53fc8e81258197a35e8603054162a5af1de8c5af13746c71ab680d9534ed87 ;; \
      *) echo "no Helm for $arch" >&2; exit 1 ;; \
    esac; \
    get() { curl --retry 6 --retry-delay 5 --retry-all-errors -fsSL -o "$1" "$2"; }; \
    get /tmp/helm.tgz "https://get.helm.sh/helm-v${HELM_VERSION}-linux-${arch}.tar.gz"; \
    echo "$helm_sum  /tmp/helm.tgz" | sha256sum -c -; \
    tar -xzf /tmp/helm.tgz -C /tmp; \
    mv "/tmp/linux-${arch}/helm" /usr/local/bin/helm; \
    get /tmp/kc.tgz \
      "https://github.com/yannh/kubeconform/releases/download/v${KUBECONFORM_VERSION}/kubeconform-linux-${arch}.tar.gz"; \
    echo "$kc_sum  /tmp/kc.tgz" | sha256sum -c -; \
    tar -xzf /tmp/kc.tgz -C /usr/local/bin kubeconform; \
    rm -rf /tmp/helm.tgz /tmp/kc.tgz "/tmp/linux-${arch}"; \
    helm version; kubeconform -v

# The strict standalone schemas of one Kubernetes release, from a pinned
# commit of kubeconform's schema repository: the test step has no network,
# and `aegis-helm-check` reads them through KUBECONFORM_SCHEMAS.
ARG K8S_SCHEMA_VERSION=v1.34.12
ARG K8S_SCHEMA_COMMIT=8f3a9bddccbbf525cf0ec3580f752659011e1fa8
RUN set -eu; \
    dir="${K8S_SCHEMA_VERSION}-standalone-strict"; \
    git init -q /tmp/schemas; \
    cd /tmp/schemas; \
    git remote add origin https://github.com/yannh/kubernetes-json-schema.git; \
    git sparse-checkout set --no-cone "/$dir/"; \
    git fetch -q --depth 1 --filter=blob:none origin "$K8S_SCHEMA_COMMIT"; \
    git checkout -q FETCH_HEAD; \
    mkdir -p /opt/kubeconform; \
    mv "$dir" /opt/kubeconform/schemas; \
    cd /; rm -rf /tmp/schemas; \
    test -f /opt/kubeconform/schemas/deployment-apps-v1.json

# Checkov in its own virtualenv, pinned as in CI (#746).
RUN python -m venv /opt/checkov \
 && /opt/checkov/bin/pip install --no-cache-dir checkov==3.4.3 \
 && ln -s /opt/checkov/bin/checkov /usr/local/bin/checkov \
 && checkov --version

COPY aegis-helm-check /usr/local/bin/aegis-helm-check

RUN mkdir -p /home/aegis && chmod -R a+rwX /home/aegis
ENV HOME=/home/aegis \
    KUBECONFORM_SCHEMAS=/opt/kubeconform/schemas \
    AWS_EC2_METADATA_DISABLED=true \
    BC_SKIP_MAPPING=TRUE \
    PIP_NO_INDEX=1
WORKDIR /work
