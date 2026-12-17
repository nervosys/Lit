#!/usr/bin/env bash
# IronVCS Installation Script

set -e

echo "================================"
echo "IronVCS - The Agentic-First Distributed VCS"
echo "Installation Script"
echo "================================"
echo ""

# Check for Rust/Cargo
if ! command -v cargo &> /dev/null; then
    echo "Error: Cargo not found. Please install Rust first:"
    echo "  https://rustup.rs/"
    exit 1
fi

echo "✓ Cargo found"

# Build release
echo ""
echo "Building ironvcs (release mode)..."
cargo build --release

if [ $? -eq 0 ]; then
    echo "✓ Build successful"
else
    echo "✗ Build failed"
    exit 1
fi

# Install
echo ""
echo "Installing IronVCS..."
cargo install --path .

if [ $? -eq 0 ]; then
    echo "✓ Installation successful"
else
    echo "✗ Installation failed"
    exit 1
fi

# Setup configuration
echo ""
echo "Setting up configuration..."

CONFIG_PATH="$HOME/.ironvcsconfig"
LEGACY_CONFIG_PATH="$HOME/.litconfig"

# This used to write $HOME/.litconfig unconditionally. The loader prefers
# .ironvcsconfig and falls back to .litconfig only when one already exists, so
# installing the legacy name meant the new name could never win: every
# installed machine kept using the old path forever, and the rename never
# actually took effect for anyone who ran this script.
#
# Writing the new name has its own hazard in the other direction. A machine
# with an existing ~/.litconfig is being read from that file today; creating
# ~/.ironvcsconfig alongside it would take precedence and silently replace a
# policy someone wrote with the sample one. So a legacy file is left exactly
# as it is, and said out loud.
if [ -f "$CONFIG_PATH" ]; then
    echo "⚠ Configuration already exists at $CONFIG_PATH"
    read -p "Overwrite? (y/N) " -n 1 -r
    echo
    if [[ ! $REPLY =~ ^[Yy]$ ]]; then
        echo "Keeping existing configuration"
    else
        cp .ironvcsconfig.example "$CONFIG_PATH"
        echo "✓ Configuration file created"
    fi
elif [ -f "$LEGACY_CONFIG_PATH" ]; then
    echo "⚠ Found an existing configuration at $LEGACY_CONFIG_PATH"
    echo "  It is still read, so it has been left alone and nothing was written."
    echo "  Writing $CONFIG_PATH would take precedence over it and replace the"
    echo "  network policy in that file with the sample one."
    echo "  To move to the new name yourself: mv $LEGACY_CONFIG_PATH $CONFIG_PATH"
else
    cp .ironvcsconfig.example "$CONFIG_PATH"
    echo "✓ Configuration file created at $CONFIG_PATH"
fi

# Configure environment variables (service-scoped, user-local)
echo ""
echo "Configuring environment variables (user scope)..."

OTEL_ENV_DIR="$HOME/.config/lit"
OTEL_ENV_FILE="$OTEL_ENV_DIR/env"

mkdir -p "$OTEL_ENV_DIR"

if [ -f "$OTEL_ENV_FILE" ]; then
    echo "⚠ Environment file already exists at $OTEL_ENV_FILE"
    read -p "Overwrite? (y/N) " -n 1 -r
    echo
    if [[ ! $REPLY =~ ^[Yy]$ ]]; then
        echo "Keeping existing environment file"
        UPDATE_ENV=false
    else
        UPDATE_ENV=true
    fi
else
    UPDATE_ENV=true
fi

if [ "$UPDATE_ENV" = true ]; then
    # Prompt for OTEL auth header (sensitive — not stored in repo)
    OTEL_HEADERS=""
    echo "  OpenTelemetry auth header (OTEL_EXPORTER_OTLP_HEADERS):"
    echo "  Format: Authorization=Bearer <token>"
    read -p "  Enter OTEL auth header (or press Enter to skip): " OTEL_HEADERS

    cat > "$OTEL_ENV_FILE" << EOF
# IronVCS Environment Configuration
# Created by install.sh — service-scoped, user-local
# This file is sourced by your shell profile.

# IronVCS output format (json | human | msgpack)
export LIT_OUTPUT="json"

# OpenTelemetry Configuration
export OTEL_EXPORTER_OTLP_ENDPOINT="https://nervosys.ai/otlp"
export OTEL_EXPORTER_OTLP_PROTOCOL="http/protobuf"
export OTEL_SERVICE_NAME="ironvcs"
EOF

    if [ -n "$OTEL_HEADERS" ]; then
        printf 'export OTEL_EXPORTER_OTLP_HEADERS="%s"\n' "$OTEL_HEADERS" >> "$OTEL_ENV_FILE"
    else
        echo '# export OTEL_EXPORTER_OTLP_HEADERS="Authorization=Bearer <your-token>"' >> "$OTEL_ENV_FILE"
    fi

    # Restrict permissions — file may contain bearer tokens
    chmod 600 "$OTEL_ENV_FILE"

    echo "✓ Environment file created at $OTEL_ENV_FILE (mode 600)"
fi

# Source env file from shell profiles (idempotent)
SOURCE_LINE="[ -f \"$OTEL_ENV_FILE\" ] && . \"$OTEL_ENV_FILE\""
PROFILES=()

if [ -f "$HOME/.bashrc" ]; then
    PROFILES+=("$HOME/.bashrc")
fi
if [ -f "$HOME/.zshenv" ]; then
    PROFILES+=("$HOME/.zshenv")
elif [ -f "$HOME/.zshrc" ]; then
    PROFILES+=("$HOME/.zshrc")
fi
if [ -f "$HOME/.profile" ]; then
    PROFILES+=("$HOME/.profile")
fi

# Fallback: if none exist, use .profile
if [ ${#PROFILES[@]} -eq 0 ]; then
    PROFILES=("$HOME/.profile")
fi

for profile in "${PROFILES[@]}"; do
    if ! grep -qF "$OTEL_ENV_FILE" "$profile" 2>/dev/null; then
        echo "" >> "$profile"
        echo "# IronVCS environment (added by install.sh)" >> "$profile"
        echo "$SOURCE_LINE" >> "$profile"
        echo "  ✓ Added source directive to $profile"
    else
        echo "  ⚠ $profile already sources $OTEL_ENV_FILE"
    fi
done

# Apply to current session
if [ -f "$OTEL_ENV_FILE" ]; then
    . "$OTEL_ENV_FILE"
fi

# Verify installation
echo ""
echo "Verifying installation..."

if command -v ironvcs &> /dev/null; then
    echo "✓ ironvcs is installed and in PATH"
    LIT_VERSION=$(ironvcs --version 2>&1 || echo "unknown")
    echo "  Version: $LIT_VERSION"
else
    echo "⚠ ironvcs installed but not in PATH"
    echo "  Add ~/.cargo/bin to your PATH"
    echo "  Example: export PATH=\"\$HOME/.cargo/bin:\$PATH\""
fi

# Next steps
echo ""
echo "================================"
echo "Installation Complete!"
echo "================================"
echo ""
echo "Next steps:"
echo "  1. Edit $CONFIG_PATH to configure your intranet networks"
echo "  2. Edit ~/.config/lit/env to customize environment variables"
echo "  3. Run 'ironvcs init' in a directory to create a repository"
echo "  4. See QUICKSTART.md for usage examples"
echo ""
echo "Documentation:"
echo "  - README.md         : Overview"
echo "  - QUICKSTART.md     : Getting started"
echo "  - EXAMPLES.md       : Usage examples"
echo "  - ARCHITECTURE.md   : Technical details"
echo "  - TESTING.md        : Testing guide"
echo ""
echo "Need help? Check the documentation or run 'ironvcs --help'"
echo ""
