import type { HandleClientError } from "@sveltejs/kit";

// Shows what the server said instead of "Internal Error".
export const handleError: HandleClientError = ({ error, message }) => ({
  message: error instanceof Error ? error.message : message,
});
