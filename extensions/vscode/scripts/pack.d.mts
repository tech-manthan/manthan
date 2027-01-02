// Types of pack.mjs for the TypeScript tests.
export declare const TARGETS: Record<string, string>;
export declare function extensionFiles(): string[];
export declare function packOne(options: { target?: string; binary?: string; out: string }): string;
