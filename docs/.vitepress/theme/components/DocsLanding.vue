<script setup lang="ts">
import { withBase } from "vitepress";

const sections = [
  {
    title: "Installation",
    text: "Download the preview and run it alongside Stable.",
    href: "/installation",
  },
  {
    title: "Usage",
    text: "Initialize a project, deploy a site, and manage published files.",
    href: "/usage/",
  },
  {
    title: "Commands",
    text: "Reference every CLI command, option, alias, and workflow.",
    href: "/usage/commands",
  },
  {
    title: "Guides",
    text: "Local testing, CI/CD, deployment and security practices.",
    href: "/guides/deployment",
  },
];
</script>

<template>
  <main class="docs-landing" aria-labelledby="docs-landing-title">
    <section class="docs-landing-hero">
      <div class="docs-landing-grid" aria-hidden="true"></div>
      <div class="docs-landing-inner">
        <p class="docs-landing-kicker">Preview documentation</p>
        <h1 id="docs-landing-title">nsyte<sup> next</sup></h1>
        <p class="docs-landing-tagline">
          Test the Rust rewrite alongside Stable. Use a separate project and test credentials.
        </p>
        <a class="docs-landing-command" :href="withBase('/installation')">Try Next →</a>
      </div>
    </section>

    <section class="docs-landing-sections" aria-label="Documentation sections">
      <a
        v-for="section in sections"
        :key="section.href"
        class="docs-landing-card"
        :href="withBase(section.href)"
      >
        <span>{{ section.title }}</span>
        <p>{{ section.text }}</p>
      </a>
    </section>
  </main>
</template>
