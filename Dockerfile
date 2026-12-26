# syntax=docker/dockerfile:1
FROM rust:alpine AS build
RUN apk add --no-cache musl-dev cmake make perl gcc g++ clang-dev linux-headers ca-certificates
WORKDIR /src
COPY Cargo.toml Cargo.lock CHANGELOG.md ./
COPY crates crates
ENV LIBSQLITE3_FLAGS="-DSQLITE_DEFAULT_MEMSTATUS=0"
# Which build this is, shown under Admin and at /version.
ARG DISTRAKKL_BUILD=dev
ARG DISTRAKKL_COMMIT=unknown
ARG DISTRAKKL_BUILT=unknown
RUN --mount=type=cache,target=/usr/local/cargo/registry --mount=type=cache,target=/src/target \
    cargo build --release --locked -p distrakkl && cp target/release/distrakkl /distrakkl && mkdir /empty

# Nothing but the program and the public certificate list: no shell, no package manager, and no
# libraries to patch.
FROM scratch
COPY --from=build /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
COPY --from=build /distrakkl /distrakkl
# Creating the folder here gives a new volume the right owner. Nothing in this image could fix it later.
COPY --from=build --chown=65532:65532 /empty /data
ENV SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt
# There is no /tmp here, and SQLite needs somewhere to put large sorts.
ENV SQLITE_TMPDIR=/data
USER 65532:65532
EXPOSE 8080
VOLUME /data
HEALTHCHECK --interval=60s --timeout=5s --start-period=120s --start-interval=5s CMD ["/distrakkl", "health"]
ENTRYPOINT ["/distrakkl"]
