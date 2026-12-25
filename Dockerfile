# One image for both roles. The default command runs an instance; the control plane overrides it:
#   obop platform serve --addr 0.0.0.0:8080 --static /srv/site --provisioner sliplane
# The Rust build is split in three so the dependencies, which change rarely and take most of the
# time, are a cached layer of their own (cargo-chef): `planner` writes a recipe of every
# dependency from the manifests alone, `build` cooks the recipe (cached until a manifest or the
# lockfile changes) and then compiles the workspace.
FROM rust:1.99.0-slim AS chef
RUN apt-get update && apt-get install -y --no-install-recommends build-essential && rm -rf /var/lib/apt/lists/*
RUN cargo install cargo-chef --locked --version 0.1.78
WORKDIR /src

FROM chef AS planner
COPY src/Cargo.toml src/Cargo.lock src/rust-toolchain.toml ./
COPY src/crates ./crates
COPY src/packages ./packages
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS build
COPY --from=planner /src/recipe.json recipe.json
RUN cargo chef cook --release --locked --recipe-path recipe.json -p obop
COPY src/Cargo.toml src/Cargo.lock src/rust-toolchain.toml ./
COPY src/crates ./crates
COPY src/packages ./packages
# The commit `obop --version` reports (crates/obop/build.rs). The image has no .git, so the build
# says it: `docker build --build-arg OBOP_BUILD_COMMIT=$(git rev-parse HEAD) .`. It is declared here,
# after the dependencies are cooked, so a new commit rebuilds the workspace and not them. Without
# it the version line ends in (unknown).
ARG OBOP_BUILD_COMMIT=
RUN cargo build --release --locked -p obop

FROM node:24-slim AS web
RUN corepack enable
WORKDIR /src
COPY src/package.json src/pnpm-lock.yaml src/pnpm-workspace.yaml ./
# pnpm-workspace.yaml names patch files (patchedDependencies); pnpm reads them on every install,
# also when the patched package is filtered out.
COPY src/patches ./patches
COPY src/web ./web
# The website (web/apps/site) is generated from these: bundled packages, the module guide, the
# ASCII hero. It has no .git here, so its changelog comes from data/changelog.snapshot.json.
COPY src/packages ./packages
COPY src/design ./design
COPY docs/MODULES.md /docs/MODULES.md
# The website reports the core version, which is the workspace version in Cargo.toml (D55).
COPY src/Cargo.toml ./Cargo.toml
# The website built into the image names no forum: a control plane runs without one unless it is
# started with OBOP_COMMUNITY on, and then the image is built with --build-arg OBOP_SITE_FORUM=1 (the
# sitemap index and robots.txt then name /community/sitemap.xml). docs/DEPLOY.md "The free trial".
ARG OBOP_SITE_FORUM=0
ENV OBOP_SITE_FORUM=${OBOP_SITE_FORUM}
RUN corepack prepare pnpm@12.6.0 --activate \
 && pnpm install --frozen-lockfile --filter '!@obop/mileage-app' --filter '!@obop/host-app' --filter '!@obop/ui-native' --filter '!@obop/storybook' \
 && OBOP_ADMIN_BASE=/admin/ pnpm --filter @obop/backoffice exec vp build \
 && pnpm --filter @obop/platform exec vp build \
 && pnpm --filter @obop/site exec vp build \
 && mkdir -p /site && cp -R web/apps/site/dist/. /site/ && cp -R web/apps/platform/dist /site/app

FROM debian:stable-slim AS cli
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl && rm -rf /var/lib/apt/lists/*
# The Sliplane CLI (SpaceCorps/Sliplane-Cli v1.4.0, linux x86_64), pinned by checksum. 1.3.0 is the
# first that reads an instance's secrets from a file and not from its command line (D117).
RUN curl -fsSL -o /tmp/sl.tgz https://github.com/SpaceCorps/Sliplane-Cli/releases/download/v1.4.0/sliplane-v1.4.0-x86_64-unknown-linux-musl.tar.gz \
 && echo "c83b7a144dfc64682ff525146e5096eb2f88ee3107a3967dd6ec1b80d128b1b0  /tmp/sl.tgz" | sha256sum -c - \
 && tar -xzf /tmp/sl.tgz -C /tmp && mv /tmp/sliplane-v1.4.0-x86_64-unknown-linux-musl/sliplane /usr/local/bin/sliplane

FROM debian:stable-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
COPY --from=cli /usr/local/bin/sliplane /usr/local/bin/sliplane
COPY src/deploy/entrypoint.sh /usr/local/bin/obop-entrypoint
COPY --from=build /src/target/release/obop /usr/local/bin/obop
COPY --from=web /src/web/apps/backoffice/dist /srv/backoffice
COPY --from=web /site /srv/site
# Apache-2.0 sections 4(a) and 4(d): the licence and the attribution notice travel with the binary.
# They are files in the image, not text the product shows to anyone.
COPY --chmod=0644 LICENSE NOTICE /usr/share/doc/obop/
EXPOSE 8080
ENTRYPOINT ["obop-entrypoint"]
# An instance serves its public site and shop at / (a friendly page until content exists) and the
# private back office at /admin/. Sliplane terminates TLS and forwards the client address.
CMD ["obop", "serve", "--addr", "0.0.0.0:8080", "--static", "/srv/backoffice", "--public-site", "--trust-proxy"]
