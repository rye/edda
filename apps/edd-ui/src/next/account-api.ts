import { FeedHttpError, type Numeric } from "./feeds";

export interface Passkey {
	id: string;
	name: string;
	domain: string;
	created_at_unix: Numeric;
	last_used_at_unix: Numeric | null;
}
export interface Session {
	id: string;
	device: string;
	created_at_unix: Numeric;
	last_seen_at_unix: Numeric;
}
export interface Account {
	account: { id: string; email: string; name: string; is_admin: boolean };
	/** What to offer. The API checks each request again. */
	can: { manage_people: boolean; maintain: boolean };
	/** The session of this browser. */
	session: string;
	/** A passkey was checked in the last few minutes, which adding and removing passkeys needs. */
	recently_verified: boolean;
	/** The main sign-in address, for a session on an earlier one. `is_ready` says that a passkey works there. */
	moved?: { origin: string; is_ready: boolean } | null;
	/** Links and notices can be sent by email. */
	sends_mail: boolean;
	passkeys: Passkey[];
	sessions: Session[];
}

/** What a link is for. Asking does not use it. */
export interface Link {
	purpose: "enroll" | "invite" | "recover" | "change_email" | "move";
	name: string;
	email: string;
	/** The address that the link was sent to. */
	sent_to: string | null;
}
/** An account, as administrators see it. */
export interface Person {
	id: string;
	email: string;
	name: string;
	is_admin: boolean;
	is_disabled: boolean;
	is_verified: boolean;
	passkeys: Numeric;
	/** Has a passkey for the main sign-in domain. */
	is_ready: boolean;
	link_expires_at_unix: Numeric | null;
}

export type PersonChange = "disable" | "enable" | "make_admin" | "remove_admin" | "sign_out";
/** One change to an account. The operator is whoever used the command line. */
export interface AccountEvent { at: string; account: string; actor: string; kind: string; detail: string | null }

/** A program on a gaming PC that uploads journals. */
export interface Collector {
	id: string;
	name: string;
	approved_by: string;
	approved_at_unix: Numeric;
	last_used_at_unix: Numeric | null;
	is_revoked: boolean;
	commanders: {
		frontier_id: string;
		name: string;
		/** The dashboard's ID, once events arrive. */
		commander: string | null;
		is_accepted: boolean | null;
	}[];
}
/** A collector that shows a code. */
export interface Pairing { name: string; is_known: boolean }

/** Calls `/v1/account`. A failure has the API's status and code. */
export async function account<T = undefined>(path: string, method = "GET", body?: object, signal?: AbortSignal): Promise<T> {
	const response = await fetch(`/v1/account${path}`, {
		method, signal, mode: "same-origin", credentials: "same-origin", cache: "no-store", redirect: "error",
		// The page's no-referrer policy would make this send `Origin: null`, which the API refuses.
		referrerPolicy: "same-origin",
		headers: body && { "content-type": "application/json" },
		body: body && JSON.stringify(body),
	});
	const text = await response.text();
	const answer = text && (() => { try { return JSON.parse(text); } catch { return undefined; } })();
	if (!response.ok) throw new FeedHttpError(response.status, answer?.error);
	return (answer || undefined) as T;
}

interface Question<Options> { ceremony: string; options: Options }

async function answer(path: string, question: Question<PublicKeyCredentialRequestOptionsJSON>) {
	const credential = await navigator.credentials.get({
		publicKey: PublicKeyCredential.parseRequestOptionsFromJSON(question.options),
	}) as PublicKeyCredential;
	await account(path, "POST", { ceremony: question.ceremony, credential: credential.toJSON() });
}

async function register(path: string, question: Question<PublicKeyCredentialCreationOptionsJSON>) {
	const credential = await navigator.credentials.create({
		publicKey: PublicKeyCredential.parseCreationOptionsFromJSON(question.options),
	}) as PublicKeyCredential;
	await account(path, "POST", { ceremony: question.ceremony, credential: credential.toJSON() });
}

export const signIn = async () => answer("/sign-in/finish", await account("/sign-in/start", "POST"));
export const verify = async () => answer("/verify/finish", await account("/verify/start", "POST"));
export const enroll = async (link: string, name: string) =>
	register("/enroll/finish", await account("/enroll/start", "POST", { link, name }));
export const addPasskey = async (name: string) =>
	register("/passkeys/finish", await account("/passkeys/start", "POST", { name }));

const codes: Record<string, string> = {
	signed_out: "You are signed out. Reload the page to sign in.",
	passkey_refused: "This passkey was not accepted. Try again, or use another one.",
	verify_again: "Confirm it's you again, then repeat this.",
	link_invalid: "This link has been used, replaced or has expired. Ask an administrator for a new one.",
	admin_required: "Only an administrator can do this.",
	own_account: "Another administrator has to do this to your account.",
	address_taken: "This address already has an account.",
	too_soon: "Too many tries. Wait a few minutes, or try again tomorrow.",
	mail_off: "This server is not set up to send email.",
	mail_failed: "The email could not be sent, so nothing has changed. Try again later.",
	invalid_request: "The server did not accept this. Check what you entered.",
	last_passkey: "You need at least one passkey to sign in. Add another one before you remove this one.",
	already_registered: "This passkey already belongs to an account.",
	code_invalid: "No collector is waiting with this code. Check it, or start pairing again on the PC to get a new one.",
	not_found: "It is already gone.",
	wrong_origin: "Open the dashboard at its sign-in address. Passkeys do not work at any other.",
	accounts_unavailable: "Accounts are unavailable right now. Try again shortly.",
};

/** What to tell the user about a failed account request or passkey prompt. */
export function failure(error: unknown): string {
	if (error instanceof FeedHttpError) return codes[error.code ?? ""] ?? "The request failed. Try again.";
	switch (error instanceof Error ? error.name : "") {
		case "NotAllowedError": case "AbortError": return "The passkey prompt was canceled or timed out.";
		case "InvalidStateError": return "This device already has a passkey for your account.";
		case "SecurityError": return codes.wrong_origin;
		default: return "The server or the passkey could not be reached. Try again.";
	}
}

/** Browsers offer passkeys only on HTTPS pages, and on this machine. */
export const passkeysSupported = () =>
	typeof PublicKeyCredential === "function" && "parseCreationOptionsFromJSON" in PublicKeyCredential;

/** A first name for a new passkey, which its owner can change. */
export function deviceName(agent = navigator.userAgent) {
	const known: [RegExp, string][] = [
		[/iPhone/, "iPhone"], [/iPad/, "iPad"], [/Android/, "Android"], [/Macintosh/, "Mac"], [/Windows/, "Windows PC"], [/Linux/, "Linux PC"],
	];
	return known.find(([pattern]) => pattern.test(agent))?.[1] ?? "This device";
}
