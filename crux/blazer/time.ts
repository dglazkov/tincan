// A time as CSS says it, read from a variable, in milliseconds (crux#198): what the snackbar's time and the tabs' slide are
// read as, in one place.

/** A time as CSS says it, `220ms` or `6s`, in milliseconds. */
export const ms = (said: string) => (said.trim().endsWith("ms") ? parseFloat(said) : parseFloat(said) * 1000);
