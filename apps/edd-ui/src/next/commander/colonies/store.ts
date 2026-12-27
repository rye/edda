/** Where plans are kept. The pages only know `PlanStore`, so that another place can take over. */
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useCallback, useContext } from "react";
import { sessionContext } from "../../access";
import { readPlan, type Plan } from "../../colony/plan";

export interface PlanStore {
	/** Whether plans are still there after the page is loaded again. */
	lasting: boolean;
	/** Those of one commander, whom `commander` tells apart from others. */
	list(commander: string): Promise<Plan[]>;
	save(commander: string, plan: Plan): Promise<void>;
	remove(commander: string, id: string): Promise<void>;
}

/** Keeps plans for as long as the page is open. */
export function memoryStore(start: readonly Plan[] = []): PlanStore {
	const kept = new Map<string, Map<string, Plan>>();
	const of = (commander: string) => {
		const own = kept.get(commander) ?? new Map(start.map(plan => [plan.id, plan]));
		kept.set(commander, own);
		return own;
	};
	return {
		lasting: false,
		list: async commander => [...of(commander).values()],
		save: async (commander, plan) => {
			if (!readPlan(JSON.parse(JSON.stringify(plan)))) throw new Error("not a plan");
			of(commander).set(plan.id, plan);
		},
		remove: async (commander, id) => { of(commander).delete(id); },
	};
}

/** The one that the pages use. A preview or test puts plans of its own here before the page opens. */
export const storage = { current: memoryStore() };

export interface Plans {
	/** The last change first. Undefined until they are here. */
	plans?: Plan[];
	failed: boolean;
	retry: () => void;
	/** Shows a change at once. If it can't be kept, the plan goes back to what was kept, and the answer is false. */
	save: (plan: Plan) => Promise<boolean>;
	/** Saves what `next` makes of the latest version of a plan, which can be newer than the one on the page. */
	update: (id: string, next: (plan: Plan) => Plan) => Promise<boolean>;
	remove: (id: string) => Promise<boolean>;
}
export function usePlans(): Plans {
	const client = useQueryClient();
	// It is another one for each commander.
	const who = String(useContext(sessionContext).revision);
	const query = useQuery({ queryKey: ["colony-plans", who], queryFn: () => storage.current.list(who), staleTime: Infinity, retry: false });
	const change = useCallback(async (next: (plans: Plan[]) => Plan[], keep: () => Promise<void>) => {
		const key = ["colony-plans", who];
		client.setQueryData<Plan[]>(key, (plans = []) => next(plans));
		try {
			await keep();
			return true;
		} catch {
			await client.invalidateQueries({ queryKey: key });
			return false;
		}
	}, [client, who]);
	const save = useCallback((plan: Plan) => {
		const now = { ...plan, updated_at: new Date().toISOString() };
		return change(plans => [now, ...plans.filter(({ id }) => id !== plan.id)], () => storage.current.save(who, now));
	}, [change, who]);
	const update = useCallback(async (id: string, next: (plan: Plan) => Plan) => {
		const plan = client.getQueryData<Plan[]>(["colony-plans", who])?.find(plan => plan.id === id);
		return plan ? save(next(plan)) : false;
	}, [client, save, who]);
	const remove = useCallback((id: string) => change(plans => plans.filter(plan => plan.id !== id), () => storage.current.remove(who, id)), [change, who]);
	return { plans: query.data, failed: query.isError && !query.data, retry: () => void query.refetch(), save, update, remove };
}
