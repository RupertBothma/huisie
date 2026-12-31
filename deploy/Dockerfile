# syntax=docker/dockerfile:1
FROM --platform=$BUILDPLATFORM rust:1.101.0-slim-trixie AS server
ARG BUILDARCH
RUN apt-get update && apt-get install -y --no-install-recommends gcc libc6-dev pkg-config \
    $(if [ "$BUILDARCH" != amd64 ]; then echo gcc-x86-64-linux-gnu libc6-dev-amd64-cross; fi) \
    && rm -rf /var/lib/apt/lists/* && rustup target add x86_64-unknown-linux-gnu
WORKDIR /source
ENV CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=x86_64-linux-gnu-gcc
COPY Cargo.toml Cargo.lock build.rs ./
COPY database database
COPY src src
ARG REVISION
RUN --mount=type=cache,target=/usr/local/cargo/registry --mount=type=cache,target=/source/target \
    test "${#REVISION}" = 40 && HUISIE_BUILD_ID="$REVISION" cargo build --release --locked --target x86_64-unknown-linux-gnu -j 4 \
    && cp target/x86_64-unknown-linux-gnu/release/huisie /huisie

FROM --platform=$BUILDPLATFORM node:24.24.0-trixie-slim AS web
WORKDIR /source
COPY package.json package-lock.json ./
RUN npm ci --ignore-scripts --no-audit --no-fund
COPY resources resources
COPY tsconfig.json vite.config.ts ./
RUN npm run build

FROM debian:trixie-slim
ARG REVISION
LABEL org.opencontainers.image.revision=$REVISION
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates python3 age \
    && rm -rf /var/lib/apt/lists/* && mkdir -p /app/storage /data && chown 10001:10001 /app/storage
WORKDIR /app
COPY --from=server /huisie /app/huisie
COPY --from=web /source/public/build public/build
COPY public/plan public/plan
COPY resources/views resources/views
COPY src/household/planning/assistant/fonts/LICENSE.txt resources/fonts/Inter-LICENSE.txt
RUN sed -i 's/"Huisie"/"Huisie Home"/g' public/plan/manifest.webmanifest \
    && sed -i 's/content="Huisie"/content="Huisie Home"/' resources/views/app.html
COPY deploy/home_runtime.py /app/
COPY --chmod=0755 deploy/home_service.py /app/deploy/run
ENV APP_NAME=Huisie APP_BASE_PATH=/app APP_ENV=production APP_DEBUG=false HUISIE_HOME=true SESSION_DRIVER=database SESSION_ENCRYPT=true SESSION_SECURE_COOKIE=true SESSION_LIFETIME=120 DB_CONNECTION=sqlite LOG_CHANNEL=stderr LOG_LEVEL=warn
EXPOSE 8080
ENTRYPOINT ["/usr/bin/python3", "-B", "/app/home_runtime.py"]
