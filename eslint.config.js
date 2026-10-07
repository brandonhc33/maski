import babelParser from "@babel/eslint-parser";
import reactHooks from "eslint-plugin-react-hooks";

export default [
  { ignores: ["dist/**", "target/**"] },
  {
    files: ["src/**/*.{ts,tsx}"],
    // Babel analiza la sintaxis; tsc comprueba tipos. typescript-eslint aún exige TS < 6.1.
    languageOptions: {
      parser: babelParser,
      parserOptions: {
        requireConfigFile: false,
        babelOptions: { babelrc: false, configFile: false, plugins: [["@babel/plugin-syntax-typescript", { isTSX: true }]] },
      },
    },
    plugins: { "react-hooks": reactHooks },
    rules: {
      "react-hooks/rules-of-hooks": "error",
      "react-hooks/exhaustive-deps": "error",
    },
  },
];
