FROM ubuntu:24.04 AS builder
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends rpm createrepo-c gnupg gcc libc6-dev
WORKDIR /build
COPY . .
RUN tests/automation/rpm/build.sh

FROM scratch
COPY --from=builder /build/work/rpm/packages.tar.gz /
