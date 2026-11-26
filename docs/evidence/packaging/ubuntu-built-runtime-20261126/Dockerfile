# ABOUTME: Builds the Ubuntu user space for the offline Linux package qualification.
# ABOUTME: Pins the base manifest and installs the native build dependencies.
FROM docker.io/library/ubuntu@sha256:562111b88caa79c71391c0c4d3c2114a7d5c35915c20561fd893cb1e07929e6b
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get -q update && apt-get -yq install --no-install-recommends build-essential ca-certificates clang cmake git libasound2-dev libxkbcommon-dev pkg-config
