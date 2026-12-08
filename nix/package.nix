{
  pkgs,
  src,
  version,
}:
let
  inherit (pkgs) lib;

  nsyte = pkgs.buildDenoApplication {
    pname = "nsyte";
    inherit version src;

    entrypoint = "src/cli.ts";
    denoDepsHash = "sha256-caJWOUsX5UOaGs2DkzniiiVs/1ac+1CoXPFdUy7Cz/k=";

    runFlags = [
      # deno2nix's wrapper adds --vendor and --node-modules-dir=auto itself, which
      # overrides deno.json's nodeModulesDir "none" (set for the changesets package.json).
      "--allow-run"
      "--allow-read"
      "--allow-write"
      "--allow-net"
      "--allow-env"
      "--allow-sys"
    ];

    runtimeInputs = [
      pkgs.git
      pkgs.which
    ]
    ++ lib.optionals pkgs.stdenv.hostPlatform.isLinux [
      pkgs.libsecret
      pkgs.xdg-utils
    ];

    meta = {
      description = "Publish your site to nostr and blossom servers";
      homepage = "https://github.com/sandwichfarm/nsyte";
      license = lib.licenses.mit;
    };
  };
in
{
  default = nsyte;
  inherit nsyte;
  denoDeps = nsyte.denoDeps;
}
