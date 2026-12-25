declare namespace Cloudflare {
  interface Env {
    TEST_SIGNING_KEY: string;
    /** The fake platform from before admitWork. */
    OLD_PLATFORM: Fetcher;
    /** The fake platform with generate and alert, as of v0.19. */
    GEN_PLATFORM: Fetcher;
  }
}

declare module "*?raw" {
  const text: string;
  export default text;
}
