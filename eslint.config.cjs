const js = require('@eslint/js');
const globals = require('globals');

const { createTypeScriptConfig } = require('./eslint.shared.cjs');

module.exports = [
  {
    ignores: [
      'node_modules/**',
      'frontend/node_modules/**',
      'frontend/dist/**',
      'playwright-report/**',
      'test-results/**',
      'desktop/electron/node_modules/**',
      'desktop/electron/test-results/**'
    ]
  },
  js.configs.recommended,
  {
    files: ['activity/worker.mjs'],
    languageOptions: { globals: globals.worker }
  },
  {
    files: ['activity/*.test.mjs'],
    languageOptions: { globals: globals.node }
  },
  {
    files: ['website/*.js'],
    languageOptions: { sourceType: 'script', globals: globals.browser }
  },
  ...createTypeScriptConfig({
    files: ['frontend/src/**/*.{ts,tsx}', 'frontend/vite.config.ts'],
    browser: true,
    node: true,
    tsconfigPath: './frontend/tsconfig.json',
    extraIgnores: ['frontend/coverage/**']
  }),
  ...createTypeScriptConfig({
    files: ['playwright.config.ts', 'tests/**/*.ts', 'desktop/electron/*.ts'],
    node: true,
    tsconfigPath: './frontend/tsconfig.json'
  }),
  {
    files: ['tests/*.spec.ts'],
    rules: {
      'no-restricted-imports': ['error', {
        paths: [{
          name: '@playwright/test',
          message: "Import from './helpers': its `test` fails on errors in the browser console."
        }]
      }]
    }
  },
  {
    files: ['*.cjs', 'desktop/electron/*.js'],
    languageOptions: {
      ecmaVersion: 'latest',
      sourceType: 'commonjs',
      globals: {
        ...globals.node
      }
    },
    rules: {
      '@typescript-eslint/no-require-imports': 'off'
    }
  }
];
