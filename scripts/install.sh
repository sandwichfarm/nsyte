#!/bin/bash
set -e

# nsyte Install Script - Downloads pre-compiled binaries and handles upgrades

REPO="sandwichfarm/nsyte"
BINARY_NAME="nsyte"
FORCE_INSTALL=false
USE_COMPRESSED=false

# Colors for output
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
BLUE='\033[0;34m'
NC='\033[0m' # No Color

print_info() {
    echo -e "${BLUE}[INFO]${NC} $1"
}

print_success() {
    echo -e "${GREEN}[SUCCESS]${NC} $1"
}

print_error() {
    echo -e "${RED}[ERROR]${NC} $1"
    exit 1
}

print_warning() {
    echo -e "${YELLOW}[WARNING]${NC} $1"
}

# Detect operating system
detect_os() {
    case "$(uname -s)" in
        Darwin*)
            OS="macos"
            ;;
        Linux*)
            OS="linux"
            ;;
        CYGWIN*|MINGW*|MSYS*)
            OS="windows"
            ;;
        *)
            print_error "Unsupported operating system: $(uname -s)"
            ;;
    esac
    
    print_info "Detected OS: $OS"
}

# Detect CPU architecture (used for macOS binaries)
detect_arch() {
    ARCH="$(uname -m)"
    case "$ARCH" in
        arm64|aarch64)
            ARCH="arm64"
            ;;
        x86_64|amd64)
            ARCH="x64"
            ;;
        *)
            print_warning "Unknown architecture: $ARCH"
            ;;
    esac
    
    print_info "Detected architecture: $ARCH"
}

# Check if command exists
command_exists() {
    command -v "$1" >/dev/null 2>&1
}

# Only compare the version at the location managed by this installer. An
# unrelated copy earlier on PATH must not suppress a new install or upgrade.
check_existing_installation() {
    local installed_path="$INSTALL_DIR/$BINARY_NAME"
    if [ ! -f "$installed_path" ]; then
        return 1
    fi
    INSTALLED_VERSION=$("$installed_path" --version 2>/dev/null | grep -oE '[0-9]+\.[0-9]+\.[0-9]+' || echo "unknown")
    print_info "Found existing nsyte installation at: $installed_path"
    print_info "Installed version: $INSTALLED_VERSION"
}

# Never consume piped script input or try to acquire a controlling terminal.
prompt_yes_no() {
    local prompt="$1"
    local response
    if [[ ! -t 0 || ! -t 1 || -n "${CI:-}" ]]; then
        return 1
    fi

    while true; do
        read -r -p "$prompt (y/n): " response || return 1
        case $response in
            [Yy]* ) return 0;;
            [Nn]* ) return 1;;
            * ) echo "Please answer yes (y) or no (n).";;
        esac
    done
}

# Offer to resolve a PATH conflict only after verifying the new installation.
handle_other_installations() {
    local current_path="$1"
    local managed_path="$INSTALL_DIR/$BINARY_NAME"
    if [[ ! -f "$current_path" || "$current_path" -ef "$managed_path" ]]; then
        return 0
    fi

    print_warning "Found nsyte installed at: $current_path"
    print_warning "This installation is not managed by this install script."
    print_info "This script installs to: $INSTALL_DIR"
    if prompt_yes_no "Would you like to remove the installation at $current_path?"; then
        print_info "Removing $current_path..."
        if [ -w "$(dirname "$current_path")" ]; then
            rm -f -- "$current_path"
        else
            print_info "Administrator access required to remove $current_path"
            sudo rm -f -- "$current_path"
        fi
        print_success "Removed installation at $current_path"
    else
        print_warning "Keeping existing installation at $current_path"
        print_warning "This may cause PATH conflicts. The first nsyte in your PATH will be used."
        print_info "Run '$managed_path --version' to check this installation."
    fi
}

# Compare semantic versions
# Returns 0 if version1 > version2, 1 if version1 < version2, 2 if equal
compare_versions() {
    local version1=$1
    local version2=$2
    
    # Remove 'v' prefix if present
    version1=${version1#v}
    version2=${version2#v}
    
    if [[ "$version1" == "$version2" ]]; then
        return 2
    fi
    
    # Split versions into parts
    IFS='.' read -ra V1 <<< "$version1"
    IFS='.' read -ra V2 <<< "$version2"
    
    # Compare major, minor, patch
    for i in 0 1 2; do
        local v1=${V1[$i]:-0}
        local v2=${V2[$i]:-0}
        
        if [[ $v1 -gt $v2 ]]; then
            return 0
        elif [[ $v1 -lt $v2 ]]; then
            return 1
        fi
    done
    
    return 2
}

# Get latest release info from GitHub
get_latest_release() {
    print_info "Fetching latest release information..."
    
    if command_exists curl; then
        LATEST_RELEASE=$(curl -s https://api.github.com/repos/$REPO/releases/latest)
    elif command_exists wget; then
        LATEST_RELEASE=$(wget -qO- https://api.github.com/repos/$REPO/releases/latest)
    else
        print_error "Neither curl nor wget found. Please install curl or wget and try again."
    fi
    
    VERSION=$(sed -nE 's/.*"tag_name"[[:space:]]*:[[:space:]]*"([^"]+)".*/\1/p' <<< "$LATEST_RELEASE")
    if [[ ! "$VERSION" =~ ^v?[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
        print_error "Could not determine latest version. Please check your internet connection."
    fi
    
    print_info "Latest version: $VERSION"
}

# Download and install/upgrade binary
install_binary() {
    local is_upgrade=false
    local backup_path=""
    local legacy_url=""
    
    # Determine binary name and install directory based on OS
    case "$OS" in
        macos)
            local macos_arch="$ARCH"
            local macos_suffix=""
            case "$macos_arch" in
                arm64)
                    macos_suffix="macos-arm64"
                    ;;
                x64|x86_64)
                    macos_suffix="macos-x64"
                    ;;
                *)
                    print_warning "Unknown macOS architecture '$macos_arch', defaulting to Intel binary (Rosetta required)"
                    macos_suffix="macos-x64"
                    ;;
            esac

            if [ "$USE_COMPRESSED" = true ]; then
                BINARY_URL="https://github.com/$REPO/releases/download/$VERSION/nsyte-${macos_suffix}-compressed-${VERSION#v}"
                legacy_url="https://github.com/$REPO/releases/download/$VERSION/nsyte-macos-compressed-${VERSION#v}"
            else
                BINARY_URL="https://github.com/$REPO/releases/download/$VERSION/nsyte-${macos_suffix}"
                legacy_url="https://github.com/$REPO/releases/download/$VERSION/nsyte-macos"
            fi
            ;;
        linux)
            if [ "$USE_COMPRESSED" = true ]; then
                BINARY_URL="https://github.com/$REPO/releases/download/$VERSION/nsyte-linux-compressed-${VERSION#v}"
            else
                BINARY_URL="https://github.com/$REPO/releases/download/$VERSION/nsyte-linux"
            fi
            ;;
        windows)
            if [ "$USE_COMPRESSED" = true ]; then
                BINARY_URL="https://github.com/$REPO/releases/download/$VERSION/nsyte-windows-compressed-${VERSION#v}.exe"
            else
                BINARY_URL="https://github.com/$REPO/releases/download/$VERSION/nsyte-windows.exe"
            fi
            ;;
    esac
    
    # Check if this is an upgrade
    if [ -f "$INSTALL_DIR/$BINARY_NAME" ]; then
        is_upgrade=true
        backup_path="$INSTALL_DIR/${BINARY_NAME}.backup"
        print_info "Creating backup of existing binary at $backup_path"
    fi
    
    if [ "$USE_COMPRESSED" = true ]; then
        print_info "Downloading compressed nsyte $VERSION..."
    else
        print_info "Downloading nsyte $VERSION..."
    fi
    
    # Create temp file
    TEMP_FILE=$(mktemp)
    trap 'rm -f -- "$TEMP_FILE"' EXIT
    
    # Download binary
    if command_exists curl; then
        if ! curl -fL -o "$TEMP_FILE" "$BINARY_URL"; then
            if [ -n "$legacy_url" ]; then
                print_warning "Primary download failed, trying legacy macOS binary..."
                curl -fL -o "$TEMP_FILE" "$legacy_url" || print_error "Download failed"
            else
                print_error "Download failed"
            fi
        fi
    elif command_exists wget; then
        if ! wget -O "$TEMP_FILE" "$BINARY_URL"; then
            if [ -n "$legacy_url" ]; then
                print_warning "Primary download failed, trying legacy macOS binary..."
                wget -O "$TEMP_FILE" "$legacy_url" || print_error "Download failed"
            else
                print_error "Download failed"
            fi
        fi
    fi
    
    # Make executable
    chmod +x "$TEMP_FILE"
    
    # Test the downloaded binary
    if ! "$TEMP_FILE" --version >/dev/null 2>&1; then
        print_error "Downloaded binary appears to be corrupted or incompatible"
    fi
    
    # Backup existing binary if upgrading
    if [ "$is_upgrade" = true ]; then
        if [ "$OS" != "windows" ]; then
            if [ -w "$INSTALL_DIR" ]; then
                cp "$INSTALL_DIR/$BINARY_NAME" "$backup_path"
            else
                sudo cp "$INSTALL_DIR/$BINARY_NAME" "$backup_path"
            fi
        else
            cp "$INSTALL_DIR/$BINARY_NAME" "$backup_path"
        fi
    fi
    
    # Install the new binary
    if [ "$OS" != "windows" ]; then
        if [ -w "$INSTALL_DIR" ]; then
            mv "$TEMP_FILE" "$INSTALL_DIR/$BINARY_NAME"
        else
            print_info "Administrator access required to install to $INSTALL_DIR"
            sudo mv "$TEMP_FILE" "$INSTALL_DIR/$BINARY_NAME"
        fi
    else
        # Windows
        mkdir -p "$INSTALL_DIR"
        mv "$TEMP_FILE" "$INSTALL_DIR/$BINARY_NAME"
    fi
    
    # Clean up backup if installation was successful
    if [ "$is_upgrade" = true ] && "$INSTALL_DIR/$BINARY_NAME" --version >/dev/null 2>&1; then
        print_info "Upgrade successful, removing backup"
        if [ "$OS" != "windows" ]; then
            if [ -w "$INSTALL_DIR" ]; then
                rm -f "$backup_path"
            else
                sudo rm -f "$backup_path"
            fi
        else
            rm -f "$backup_path"
        fi
    elif [ "$is_upgrade" = true ]; then
        # Restore backup if something went wrong
        print_warning "Installation verification failed, restoring backup"
        if [ "$OS" != "windows" ]; then
            if [ -w "$INSTALL_DIR" ]; then
                mv "$backup_path" "$INSTALL_DIR/$BINARY_NAME"
            else
                sudo mv "$backup_path" "$INSTALL_DIR/$BINARY_NAME"
            fi
        else
            mv "$backup_path" "$INSTALL_DIR/$BINARY_NAME"
        fi
        print_error "Upgrade failed, previous version restored"
    fi
    
    if [ "$is_upgrade" = true ]; then
        print_success "nsyte upgraded successfully to $VERSION"
    else
        print_success "nsyte $VERSION installed successfully to $INSTALL_DIR/$BINARY_NAME"
    fi
    
    # Add to PATH instructions for Windows
    if [ "$OS" = "windows" ] && [ "$is_upgrade" = false ]; then
        print_info "Add $INSTALL_DIR to your PATH to use nsyte from anywhere"
    fi
}

# Parse command line arguments
parse_args() {
    while [[ $# -gt 0 ]]; do
        case $1 in
            -f|--force)
                FORCE_INSTALL=true
                shift
                ;;
            -c|--compressed)
                USE_COMPRESSED=true
                shift
                ;;
            -h|--help)
                echo "nsyte Install Script"
                echo ""
                echo "Usage: install.sh [OPTIONS]"
                echo ""
                echo "Options:"
                echo "  -f, --force       Force installation even if version is already up to date"
                echo "  -c, --compressed  Install compressed executable where available"
                echo "  -h, --help        Show this help message"
                exit 0
                ;;
            *)
                print_error "Unknown option: $1"
                ;;
        esac
    done
}

# Main installation logic
main() {
    echo "🚀 nsyte Install Script"
    echo "======================="
    echo ""
    
    # Parse command line arguments
    parse_args "$@"
    
    detect_os
    detect_arch
    
    # Determine expected install directory based on OS
    case "$OS" in
        macos|linux)
            INSTALL_DIR="/usr/local/bin"
            ;;
        windows)
            INSTALL_DIR="$HOME/bin"
            BINARY_NAME="nsyte.exe"
            ;;
    esac
    
    # Check for existing installation
    local was_installed=false
    local path_binary
    path_binary=$(command -v nsyte || true)
    if check_existing_installation; then
        was_installed=true
        get_latest_release
        
        # Compare versions
        local comparison_result=0
        compare_versions "${VERSION#v}" "${INSTALLED_VERSION#v}" || comparison_result=$?
        
        if [ $comparison_result -eq 2 ] && [ "$FORCE_INSTALL" = false ]; then
            print_success "nsyte is already up to date (version $INSTALLED_VERSION)"
            print_info "Use --force to reinstall anyway"
            exit 0
        elif [ $comparison_result -eq 1 ] && [ "$FORCE_INSTALL" = false ]; then
            print_warning "Installed version ($INSTALLED_VERSION) is newer than latest release ($VERSION)"
            print_info "Use --force to downgrade"
            exit 0
        elif [ $comparison_result -eq 0 ]; then
            print_info "New version available: $VERSION (current: $INSTALLED_VERSION)"
            print_info "Proceeding with upgrade..."
        elif [ "$FORCE_INSTALL" = true ]; then
            print_info "Force installing version $VERSION..."
        fi
    else
        print_info "No existing installation found"
        get_latest_release
        print_info "Installing nsyte $VERSION..."
    fi
    
    install_binary
    
    echo ""
    local prev_version="$INSTALLED_VERSION"
    
    # Verify the installation by checking the specific binary we just installed
    if [ -f "$INSTALL_DIR/$BINARY_NAME" ] && "$INSTALL_DIR/$BINARY_NAME" --version >/dev/null 2>&1; then
        local new_version
        new_version=$("$INSTALL_DIR/$BINARY_NAME" --version 2>/dev/null | grep -oE '[0-9]+\.[0-9]+\.[0-9]+' || echo "unknown")
        
        if [ "$was_installed" = true ] && [ "$prev_version" != "${new_version#v}" ]; then
            print_success "Upgrade complete!"
            print_info "nsyte has been upgraded from $prev_version to ${new_version#v}"
        else
            print_success "Installation complete!"
        fi
        
        print_info "Run 'nsyte --version' to verify the installation"
        handle_other_installations "$path_binary"
        
        # Only show init message for new installations
        if [ "$was_installed" = false ]; then
            print_info "Run 'nsyte init' to get started"
        fi
    else
        print_error "Installation verification failed"
    fi
}

# Run main function
main "$@"
