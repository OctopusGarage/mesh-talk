export class ConnectionProblem extends Error {
  constructor(origin: string, status?: number);
  origin: string;
  status: number;
}
export function contact(url: URL, options: RequestInit): Promise<Response>;
export function identityReply(response: Response): Promise<{
  signature: string;
  accountAccess?: boolean;
}>;
