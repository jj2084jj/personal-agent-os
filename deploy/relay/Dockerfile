# Container image for platforms that run containers (Fly.io, Cloud Run, ECS, …).
# Build from the unpacked dist/pao-relay-src.tar.gz directory: docker build -t pao-relay .
# TLS is expected from the platform's load balancer or a proxy in front.
FROM rust:1-slim AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release

FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=build /src/target/release/pao-relay /pao-relay
EXPOSE 8787
ENTRYPOINT ["/pao-relay", "0.0.0.0:8787"]
