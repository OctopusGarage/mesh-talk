export function renderMarkdown(body: string): string;
export function escapeHtml(value: unknown): string;
export function articleSections(body: string, prefix?: string): { html: string; contents: string };
