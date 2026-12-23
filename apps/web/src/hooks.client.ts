import type { HandleClientError } from "@sveltejs/kit/hooks";

// Shows what the server said instead of "Internal Error".
export const handleError: HandleClientError = ({ kind, error }) => {
  if (kind === "unknown" && error instanceof Error) return { message: error.message };
};
