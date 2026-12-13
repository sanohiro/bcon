# bcon development image
# Build and test on Linux with DRM/KMS support

FROM rust:1.82-bookworm

# Install system libraries
RUN apt-get update && apt-get install -y \
    # DRM/KMS/GBM
    libdrm-dev \
    libgbm-dev \
    # EGL/OpenGL ES
    libegl1-mesa-dev \
    libgles2-mesa-dev \
    # Wayland dependency for GBM
    libwayland-dev \
    wayland-protocols \
    # Input
    libxkbcommon-dev \
    libinput-dev \
    libudev-dev \
    # D-Bus (fcitx5 IME)
    libdbus-1-dev \
    # Build tools
    pkg-config \
    cmake \
    clang \
    # CJK fonts
    fonts-noto-cjk \
    # Ligature tests
    wget unzip fontconfig \
    # Debugging tools
    gdb \
    strace \
    && rm -rf /var/lib/apt/lists/*

# Install Fira Code for ligature tests
RUN mkdir -p /usr/share/fonts/truetype/firacode && \
    wget -q "https://github.com/tonsky/FiraCode/releases/download/6.2/Fira_Code_v6.2.zip" -O /tmp/firacode.zip && \
    unzip -q /tmp/firacode.zip -d /tmp/firacode && \
    cp /tmp/firacode/ttf/*.ttf /usr/share/fonts/truetype/firacode/ && \
    fc-cache -f && \
    rm -rf /tmp/firacode /tmp/firacode.zip

# Working directory
WORKDIR /app

# Copy the Cargo manifest first to cache dependencies
COPY Cargo.toml Cargo.lock* ./

# Build a stub binary so source changes can reuse compiled dependencies
RUN mkdir -p src && echo "fn main() {}" > src/main.rs
RUN cargo build --release 2>/dev/null || true
RUN rm -rf src

# Copy the project source
COPY . .

# Build bcon
RUN cargo build --release

# Default command
CMD ["cargo", "run", "--release"]
