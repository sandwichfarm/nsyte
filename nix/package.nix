{
  pkgs,
  src,
  version,
}:
let
  inherit (pkgs) lib;
  runtimeTools = [
    pkgs.git
    pkgs.which
  ]
  ++ lib.optionals pkgs.stdenv.hostPlatform.isLinux [
    pkgs.libsecret
    pkgs.xdg-utils
  ];

  nsyte = pkgs.rustPlatform.buildRustPackage {
    pname = "nsyte";
    inherit version src;

    cargoBuildFlags = [
      "--locked"
      "--bin"
      "nsyte"
    ];
    cargoLock = {
      lockFile = ../Cargo.lock;
      outputHashes = {
        "rustic-applesauce-0.1.0" = "sha256-aVE3jAufT3o8Ij9MXMGjsbZSCuGNdslySJajXZ9jFew=";
      };
    };

    # Both unit and integration tests use loopback sockets. The native CI
    # runners execute them outside the sandbox. Check the installed CLI below.
    doCheck = false;
    nativeBuildInputs = [ pkgs.makeBinaryWrapper ];
    postFixup = ''
      wrapProgram "$out/bin/nsyte" --suffix PATH : "${lib.makeBinPath runtimeTools}"
    '';

    doInstallCheck = true;
    installCheckPhase = ''
      runHook preInstallCheck
      "$out/bin/nsyte" --version | grep -F -- "${version}"
      runHook postInstallCheck
    '';

    meta = {
      description = "Publish your site to nostr and blossom servers";
      homepage = "https://github.com/sandwichfarm/nsyte";
      license = lib.licenses.mit;
      mainProgram = "nsyte";
    };
  };
in
{
  default = nsyte;
  inherit nsyte;
  inherit (nsyte) cargoDeps;
}
