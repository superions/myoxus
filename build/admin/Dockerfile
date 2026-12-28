# syntax=docker/dockerfile:1

# Extract only workspace manifests and CLI shims so source edits under
# client/, virgultum/ or tools/ keep the Yarn install layer cached in BuildKit.
FROM node:26-trixie-slim AS manifests
RUN --mount=type=bind,source=tools,target=/src/tools \
    --mount=type=bind,source=virgultum,target=/src/virgultum \
    --mount=type=bind,source=client/admin/workspaces,target=/src/client/admin/workspaces \
    --mount=type=bind,source=client/libs,target=/src/client/libs \
    set -eu; \
    mkdir -p /manifests; \
    cd /src; \
    find tools virgultum client \
      \( -name node_modules -o -name dist \) -prune \
      -o -name package.json -type f -exec cp --parents --preserve=mode {} /manifests/ \;; \
    cp --parents --preserve=mode -r tools/cli/bin /manifests/; \
    find /manifests -exec touch -h -d '2020-01-01T00:00:00Z' {} +

FROM node:26-trixie-slim AS build
WORKDIR /workspace

COPY package.json yarn.lock .yarnrc.yml ./
COPY .yarn/ .yarn/
COPY .npmrc .nvmrc ./
COPY --from=manifests /manifests/ ./

RUN --mount=type=cache,id=myoxus-yarn-cache,target=/usr/local/share/.cache/yarn,sharing=locked \
    YARN_CACHE_FOLDER=/usr/local/share/.cache/yarn \
    node .yarn/releases/yarn-4.19.0.cjs workspaces focus @myoxus/admin @myoxus-tools/cli

COPY build/scripts/icons/document-icons.mjs build/scripts/icons/document-icons.mjs
COPY server/static/icons/document-icons.json server/static/icons/document-icons.json
COPY server/static/branding/theme-catalog.json server/static/branding/theme-catalog.json
COPY virgultum/ virgultum/
RUN node .yarn/releases/yarn-4.19.0.cjs workspace @virgultum/icons build

COPY tsconfig.json tsconfig.web.json ./
COPY tools/ tools/
COPY build/scripts/release/write-release-identity.mjs build/scripts/release/write-release-identity.mjs
COPY assets/ assets/
COPY build/scripts/frontends/verify-public-static-root.sh build/scripts/frontends/verify-public-static-root.sh
COPY client/libs/ client/libs/
COPY client/admin/workspaces/ client/admin/workspaces/
RUN rm -rf client/admin/workspaces/admin/dist client/libs/i18n/dist
# Release metadata must not invalidate dependency installation or icon generation.
ARG GITHUB_SHA=localdev
ARG MYOXUS_CLIENT_VERSION
ENV GITHUB_SHA=${GITHUB_SHA}

RUN node build/scripts/release/write-release-identity.mjs \
      --role admin \
      --revision "${GITHUB_SHA}" \
      --expected-version "${MYOXUS_CLIENT_VERSION}" \
      --output /out/release.json

RUN PUBLIC_PATH=/ node tools/cli/bin/runner.js tools/cli/src/myoxus.ts build -p @myoxus/admin

RUN mkdir -p /out/frontends/admin \
  && cp -a client/admin/workspaces/admin/dist/. /out/frontends/admin/
RUN find /out/frontends/admin -type d -name "__tests__" -prune -exec rm -rf {} + \
  && find /out/frontends/admin -type f \( \
       -name "*.map" -o \
       -name "*.spec.js" -o \
       -name "*.d.ts" -o \
       -name "tsconfig.tsbuildinfo" \
     \) -delete
RUN build/scripts/frontends/verify-public-static-root.sh /out/frontends/admin

FROM scratch AS artifact

COPY --from=build /out/frontends/admin/ /myoxus-artifact/admin/
COPY --from=build /out/release.json /myoxus-artifact/release.json

ARG GITHUB_SHA=localdev
ARG MYOXUS_CLIENT_VERSION
LABEL org.opencontainers.image.title="Myoxus Admin static artifact" \
      org.opencontainers.image.version="${MYOXUS_CLIENT_VERSION}" \
      org.opencontainers.image.revision="${GITHUB_SHA}" \
      org.opencontainers.image.source="https://github.com/superions/myoxus"
