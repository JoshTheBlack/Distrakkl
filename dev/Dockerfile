# The build tools, so that nothing but Docker is needed on the machine.
FROM rust:alpine
RUN apk add --no-cache musl-dev cmake make perl gcc g++ clang-dev lld linux-headers ca-certificates python3 curl \
 && rustup component add clippy rustfmt
ENV CARGO_TARGET_DIR=/target CARGO_TERM_COLOR=never LIBSQLITE3_FLAGS="-DSQLITE_DEFAULT_MEMSTATUS=0"
WORKDIR /src
