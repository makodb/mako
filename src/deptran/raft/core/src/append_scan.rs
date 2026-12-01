//! Read-only first-conflict scan shared by the physical append handler.
use crate::*;
use vstd::prelude::*;
verus! {
#[allow(clippy::unnecessary_unwrap)]
pub fn first_conflict<C>(core:&RaftCore<C>,leader_prev_log_index:u64) -> (r:(bool,bool,u64,u64))
    requires core.inv(),leader_prev_log_index as int<=core.raft_log_.spec_last_index(),
        leader_prev_log_index as int+core.decoded_terms_@.len()<raft_index_limit(),
        forall|j:int| 0<=j<core.decoded_terms_@.len() ==> #[trigger] core.decoded_terms_@[j]>=1,
    ensures ({
        let (write,truncate,first,i)=r;
        let count=core.decoded_terms_@.len();
        let last=core.raft_log_.spec_last_index();
        &&& i<=count
        &&& (!write ==> leader_prev_log_index as int+count<=last && !truncate && i==count)
        &&& (write ==> {
            &&& leader_prev_log_index<first && first as int<=leader_prev_log_index as int+count
            &&& first as int<=last+1 && truncate==(first<=last)
            &&& first as int==leader_prev_log_index as int+i+1
            &&& leader_prev_log_index as int+i<=last
            &&& !(core.raft_log_.spec_holds(first as int)
                && core.raft_log_.view()[first as int-core.raft_log_.spec_base()].spec_has_value()
                && core.raft_log_.view()[first as int-core.raft_log_.spec_base()].spec_term()==core.decoded_terms_@[i as int])
        })
        &&& (core.log_entries_ok() ==> forall|j:int| 0<=j<i ==> #[trigger] core.decoded_terms_@[j]
            == core.raft_log_.view()[leader_prev_log_index as int+j+1-core.raft_log_.spec_base()].spec_term())
        &&& (core.log_entries_ok() && i>0 ==> leader_prev_log_index as int+1>=core.raft_log_.spec_base())
    }),
{
    let decoded_count=core.decoded_terms_.len() as u64;
    let old_last_log_index=core.raft_log_.last_index();
    let mut have_first_write = false;
    let mut truncate_suffix = false;
    let mut first_write_index: u64 = 0;
    let mut i: u64 = 0;
    while i < decoded_count
        invariant_except_break
            !have_first_write,
            !truncate_suffix,
            // every slot passed so far is held, so the first write comes at
            // most one past the old tail: the log never gets a hole
            leader_prev_log_index as int + i <= old_last_log_index,
        invariant
            core.inv(),
            decoded_count == core.decoded_terms_@.len(),
            leader_prev_log_index as int + decoded_count < raft_index_limit(),
            old_last_log_index == core.raft_log_.spec_last_index(),
            i <= decoded_count,
            // [M12] the log is the handler's entry log; the batch's terms are
            // terms (F4); the slots passed so far hold them
            forall|j: int| 0 <= j < decoded_count ==> #[trigger] core.decoded_terms_@[j] >= 1,
            core.log_entries_ok() ==> forall|j: int| 0 <= j < i ==> #[trigger] core.decoded_terms_@[j]
                == core.raft_log_.view()[leader_prev_log_index as int + j + 1 - core.raft_log_.spec_base()].spec_term(),
            // [Part B] a slot passed is held: the first is at or past the base
            core.log_entries_ok() && i > 0 ==> leader_prev_log_index as int + 1 >= core.raft_log_.spec_base(),
        ensures
            !have_first_write ==> leader_prev_log_index as int + decoded_count <= old_last_log_index,
            !have_first_write ==> !truncate_suffix,
            have_first_write ==> {
                &&& leader_prev_log_index < first_write_index
                &&& first_write_index as int <= leader_prev_log_index as int + decoded_count
                &&& first_write_index as int <= old_last_log_index as int + 1
                &&& truncate_suffix == (first_write_index <= old_last_log_index)
            },
            // [M12] the first write is at slot i: absent, without a value, or
            // of another term; none when the scan ran through
            !have_first_write ==> i == decoded_count,
            have_first_write ==> {
                &&& first_write_index as int == leader_prev_log_index as int + i + 1
                &&& leader_prev_log_index as int + i <= old_last_log_index
                &&& !(core.raft_log_.spec_holds(leader_prev_log_index as int + i + 1)
                    && core.raft_log_.view()[leader_prev_log_index as int + i + 1 - core.raft_log_.spec_base()].spec_has_value()
                    && core.raft_log_.view()[leader_prev_log_index as int + i + 1 - core.raft_log_.spec_base()].spec_term()
                        == core.decoded_terms_@[i as int])
            },
        decreases decoded_count - i,
    {
        let index = leader_prev_log_index + i + 1;
        // ONE lookup per entry, as the original had. The lookup itself is
        // Rust -- the log is a Rust type -- and only "does this slot hold a
        // payload" crosses, because janus::Command is opaque here.
        let mut local_exists: bool = false;
        let mut local_term: i64 = 0;
        let slot = core.raft_log_.get(index);
        if slot.is_some() {
            let entry: &RaftEntry<C> = slot.unwrap();
            local_exists = entry.has_value();  // [move, M6]
            if local_exists {
                local_term = entry.term();
            }
        }
        // In bounds by construction: decoded_count IS decoded_terms_.len(),
        // the loop condition is i < decoded_count, and nothing in the body
        // touches the vector. The kernel this replaces needed a verify only
        // because i arrived across the language boundary.
        let incoming_term: i64 = core.decoded_terms_[i as usize];  // [move, M1]
        if raft_server_append_entry_conflicts(local_exists, local_term as u64,
                                              incoming_term as u64) {
            have_first_write = true;
            first_write_index = index;
            truncate_suffix = index <= old_last_log_index;
            break;
        }
        proof {
            // [M12] no conflict: the slot holds the incoming term (both terms
            // are non-negative, so their u64 casts are the terms)
            if core.log_entries_ok() {
                core.raft_log_.lemma_wf_bounds();
                let q = index as int - core.raft_log_.spec_base();
                assert(0 <= q < core.raft_log_.view().len());
                assert(leader_prev_log_index as int + 1 >= core.raft_log_.spec_base());  // [Part B]
                assert(core.raft_log_.view()[q].spec_term() >= 0);
                assert(local_term >= 0);
                assert(local_term == incoming_term);
            }
        }
        i += 1;
    }

    (have_first_write,truncate_suffix,first_write_index,i)
}
}
