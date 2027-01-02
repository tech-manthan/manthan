import { defineConfig } from 'vitest/config';

export default defineConfig({
  test: {
    include: ['test/unit/**/*.test.ts'],
    // This machine and CI runners are small: two workers are enough.
    maxWorkers: 2,
    testTimeout: 10_000,
  },
});
