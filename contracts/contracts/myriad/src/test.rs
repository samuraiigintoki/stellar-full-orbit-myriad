#![cfg(test)]

use super::*;
use soroban_sdk::testutils::storage::{Instance as _, Persistent as _};
use soroban_sdk::testutils::{
    Address as _, Ledger as _, MockAuth, MockAuthInvoke, MuxedAddress as _,
};
use soroban_sdk::{token, vec, Address, Env, IntoVal, InvokeError, MuxedAddress};

/// A fresh Myriad backed by a Stellar Asset Contract. Auths are mocked so the
/// contract-side `require_auth` calls succeed without real signatures.
fn setup(env: &Env) -> (Address, Address, Address, MyriadClient<'_>) {
    env.mock_all_auths();
    let admin = Address::generate(env);
    let sac = env.register_stellar_asset_contract_v2(admin.clone());
    let contract_id = env.register(Myriad, ());
    let client = MyriadClient::new(env, &contract_id);
    client.init(&admin, &sac.address());
    (admin, sac.address(), contract_id, client)
}

fn mint(env: &Env, token: &Address, to: &Address, amount: i128) {
    token::StellarAssetClient::new(env, token).mint(to, &amount);
}

fn balance(env: &Env, token: &Address, who: &Address) -> i128 {
    token::Client::new(env, token).balance(who)
}

/// Myriad under a small ledger window: the test sets a 60k minimum persistent
/// TTL so the SAC (which never extends its own TTL) stays live across a 50k
/// ledger jump, while Myriad's 100k threshold triggers an explicit refresh.
fn setup_short_ttl(env: &Env) -> (Address, Address, Address, MyriadClient<'_>) {
    env.ledger().set_min_persistent_entry_ttl(60_000);
    env.ledger().set_max_entry_ttl(100_000);
    setup(env)
}

#[test]
fn init_is_one_time() {
    let env = Env::default();
    let (admin, token, _cid, client) = setup(&env);
    assert_eq!(
        client.try_init(&admin, &token),
        Err(Ok(Error::AlreadyInitialized))
    );
}

#[test]
fn register_binds_an_owner_once() {
    let env = Env::default();
    let (_admin, _token, _cid, client) = setup(&env);
    let owner = Address::generate(&env);

    client.register(&9, &owner);
    assert_eq!(client.owner_of(&9), Some(owner.clone()));

    // the same owner is idempotent
    client.register(&9, &owner);

    // a different owner cannot take the id
    let other = Address::generate(&env);
    assert_eq!(client.try_register(&9, &other), Err(Ok(Error::IdTaken)));
    assert_eq!(client.owner_of(&9), Some(owner));
}

#[test]
fn deposit_credits_the_id_and_moves_tokens_into_the_pool() {
    let env = Env::default();
    let (_admin, token, cid, client) = setup(&env);
    let owner = Address::generate(&env);
    let payer = Address::generate(&env);
    mint(&env, &token, &payer, 1_000);
    client.register(&7, &owner);

    // W(cid, 7): a deposit address on this contract
    let to = MuxedAddress::new(cid.clone(), 7);
    let id = client.deposit(&payer, &to, &500);

    assert_eq!(id, 7);
    assert_eq!(client.credit_of(&7), 500);
    assert_eq!(client.total_credit(), 500);
    assert_eq!(client.pooled(), 500);
    assert_eq!(balance(&env, &token, &cid), 500);
    assert_eq!(balance(&env, &token, &payer), 500);
}

#[test]
fn deposit_rejections() {
    let env = Env::default();
    let (_admin, token, cid, client) = setup(&env);
    let payer = Address::generate(&env);
    mint(&env, &token, &payer, 1_000);

    // a plain (non-muxed) address carries no id
    let plain = MuxedAddress::from(cid.clone());
    assert_eq!(client.try_deposit(&payer, &plain, &1), Err(Ok(Error::NoId)));

    // a muxed address for some other contract must not be accepted
    let foreign = MuxedAddress::new(Address::generate(&env), 1);
    assert_eq!(
        client.try_deposit(&payer, &foreign, &1),
        Err(Ok(Error::NotMyriad))
    );

    // non-positive amounts
    let to = MuxedAddress::new(cid.clone(), 1);
    assert_eq!(
        client.try_deposit(&payer, &to, &0),
        Err(Ok(Error::BadAmount))
    );
    assert_eq!(
        client.try_deposit(&payer, &to, &-1),
        Err(Ok(Error::BadAmount))
    );
}

#[test]
fn deposit_rejects_unregistered_id() {
    let env = Env::default();
    let (_admin, token, cid, client) = setup(&env);
    let payer = Address::generate(&env);
    mint(&env, &token, &payer, 1_000);

    // id 55 has no registered owner
    let to = MuxedAddress::new(cid.clone(), 55);
    assert_eq!(
        client.try_deposit(&payer, &to, &10),
        Err(Ok(Error::UnknownId))
    );
    assert_eq!(balance(&env, &token, &payer), 1_000);
    assert_eq!(balance(&env, &token, &cid), 0);
    assert_eq!(client.credit_of(&55), 0);
    assert_eq!(client.total_credit(), 0);
}

#[test]
fn deposit_requires_payer_auth() {
    let env = Env::default();
    let (_admin, token, cid, client) = setup(&env);
    let owner = Address::generate(&env);
    let payer = Address::generate(&env);
    mint(&env, &token, &payer, 1_000);
    client.register(&7, &owner);
    let to = MuxedAddress::new(cid.clone(), 7);

    // Only the token transfer is authorized for the payer, not Myriad's deposit
    // call. If Myriad dropped `from.require_auth()`, the SAC transfer's own auth
    // check would pass and the deposit would go through.
    let auths = [MockAuth {
        address: &payer,
        invoke: &MockAuthInvoke {
            contract: &token,
            fn_name: "transfer",
            args: vec![
                &env,
                payer.clone().into_val(&env),
                to.clone().into_val(&env),
                100i128.into_val(&env),
            ],
            sub_invokes: &[],
        },
    }];
    assert_eq!(
        client.mock_auths(&auths).try_deposit(&payer, &to, &100),
        Err(Err(InvokeError::Abort))
    );
    assert_eq!(balance(&env, &token, &payer), 1_000);
    assert_eq!(balance(&env, &token, &cid), 0);
    assert_eq!(client.credit_of(&7), 0);
    assert_eq!(client.total_credit(), 0);
}

#[test]
fn owner_withdraws_credited_balance() {
    let env = Env::default();
    let (_admin, token, cid, client) = setup(&env);
    let owner = Address::generate(&env);
    let payer = Address::generate(&env);
    mint(&env, &token, &payer, 1_000);

    client.register(&7, &owner);
    client.deposit(&payer, MuxedAddress::new(cid.clone(), 7), &500);

    client.withdraw(&7, &300);
    assert_eq!(balance(&env, &token, &owner), 300);
    assert_eq!(client.credit_of(&7), 200);
    assert_eq!(client.total_credit(), 200);
    assert_eq!(client.pooled(), 200);

    // cannot withdraw more than credited, nor from an unknown id
    assert_eq!(
        client.try_withdraw(&7, &300),
        Err(Ok(Error::InsufficientCredit))
    );
    assert_eq!(client.try_withdraw(&123, &1), Err(Ok(Error::UnknownId)));
}

#[test]
fn withdraw_requires_owner_auth() {
    let env = Env::default();
    let (_admin, token, cid, client) = setup(&env);
    let owner = Address::generate(&env);
    let attacker = Address::generate(&env);
    let payer = Address::generate(&env);
    mint(&env, &token, &payer, 1_000);
    client.register(&7, &owner);
    client.deposit(&payer, MuxedAddress::new(cid.clone(), 7), &500);

    // id 7 is registered and funded; only the attacker authorizes the call.
    let auths = [MockAuth {
        address: &attacker,
        invoke: &MockAuthInvoke {
            contract: &cid,
            fn_name: "withdraw",
            args: vec![&env, 7u64.into_val(&env), 100i128.into_val(&env)],
            sub_invokes: &[],
        },
    }];
    assert_eq!(
        client.mock_auths(&auths).try_withdraw(&7, &100),
        Err(Err(InvokeError::Abort))
    );
    assert_eq!(client.credit_of(&7), 500);
    assert_eq!(client.total_credit(), 500);
    assert_eq!(client.pooled(), 500);
    assert_eq!(balance(&env, &token, &owner), 0);
}

#[test]
fn reconcile_attributes_a_plain_send_within_the_pool() {
    let env = Env::default();
    let (_admin, token, cid, client) = setup(&env);
    let owner = Address::generate(&env);
    let payer = Address::generate(&env);
    mint(&env, &token, &payer, 1_000);
    client.register(&3, &owner);

    // plain send: straight to the W address, no call to Myriad, so no on-chain credit yet
    let w = MuxedAddress::new(cid.clone(), 3);
    token::Client::new(&env, &token).transfer(&payer, &w, &400);
    assert_eq!(client.pooled(), 400);
    assert_eq!(client.total_credit(), 0);
    assert_eq!(client.credit_of(&3), 0);

    // the operator attributes the deposit
    client.reconcile(&3, &400);
    assert_eq!(client.credit_of(&3), 400);
    assert_eq!(client.total_credit(), 400);

    // it can never allocate more than the pool holds
    assert_eq!(client.try_reconcile(&3, &1), Err(Ok(Error::OverAllocated)));
}

#[test]
fn reconcile_rejects_unregistered_id() {
    let env = Env::default();
    let (_admin, token, cid, client) = setup(&env);
    let payer = Address::generate(&env);
    mint(&env, &token, &payer, 1_000);

    // fund the pool for a plain send to an id that has no owner
    let w = MuxedAddress::new(cid.clone(), 44);
    token::Client::new(&env, &token).transfer(&payer, &w, &400);
    assert_eq!(client.pooled(), 400);

    assert_eq!(client.try_reconcile(&44, &400), Err(Ok(Error::UnknownId)));
    assert_eq!(client.credit_of(&44), 0);
    assert_eq!(client.total_credit(), 0);
    assert_eq!(client.pooled(), 400);
}

#[test]
fn register_requires_admin_auth() {
    let env = Env::default();
    let (_admin, _token, cid, client) = setup(&env);
    let attacker = Address::generate(&env);
    let owner = Address::generate(&env);

    // Only the attacker authorizes the call; the admin never does.
    let auths = [MockAuth {
        address: &attacker,
        invoke: &MockAuthInvoke {
            contract: &cid,
            fn_name: "register",
            args: vec![&env, 9u64.into_val(&env), owner.clone().into_val(&env)],
            sub_invokes: &[],
        },
    }];
    assert_eq!(
        client.mock_auths(&auths).try_register(&9, &owner),
        Err(Err(InvokeError::Abort))
    );
    assert_eq!(client.owner_of(&9), None);

    // the admin can still register the same id
    client.register(&9, &owner);
    assert_eq!(client.owner_of(&9), Some(owner));
}

#[test]
fn reconcile_requires_admin_auth() {
    let env = Env::default();
    let (_admin, token, cid, client) = setup(&env);
    let owner = Address::generate(&env);
    let attacker = Address::generate(&env);
    let payer = Address::generate(&env);
    mint(&env, &token, &payer, 1_000);
    client.register(&7, &owner);
    token::Client::new(&env, &token).transfer(&payer, MuxedAddress::new(cid.clone(), 7), &400);
    assert_eq!(client.pooled(), 400);

    // id 7 is registered and the pool can cover 400; without the admin auth
    // check this reconciliation would succeed.
    let auths = [MockAuth {
        address: &attacker,
        invoke: &MockAuthInvoke {
            contract: &cid,
            fn_name: "reconcile",
            args: vec![&env, 7u64.into_val(&env), 400i128.into_val(&env)],
            sub_invokes: &[],
        },
    }];
    assert_eq!(
        client.mock_auths(&auths).try_reconcile(&7, &400),
        Err(Err(InvokeError::Abort))
    );
    assert_eq!(client.credit_of(&7), 0);
    assert_eq!(client.total_credit(), 0);
    assert_eq!(client.pooled(), 400);
}

#[test]
fn total_credit_tracks_the_true_sum_and_stays_within_the_pool() {
    let env = Env::default();
    let (_admin, token, cid, client) = setup(&env);
    let alice = Address::generate(&env);
    let owner = Address::generate(&env);
    mint(&env, &token, &alice, 2_000);

    client.register(&1, &owner);
    client.register(&2, &owner);
    client.register(&3, &owner);
    client.deposit(&alice, MuxedAddress::new(cid.clone(), 1), &300);
    client.deposit(&alice, MuxedAddress::new(cid.clone(), 2), &700);

    // a plain send for id 3, then reconciled
    token::Client::new(&env, &token).transfer(&alice, MuxedAddress::new(cid.clone(), 3), &200);
    client.reconcile(&3, &200);
    client.withdraw(&1, &100);

    assert_eq!(client.credit_of(&1), 200);
    assert_eq!(client.credit_of(&2), 700);
    assert_eq!(client.credit_of(&3), 200);

    let total = client.total_credit();
    assert_eq!(total, 200 + 700 + 200);
    assert!(total <= client.pooled(), "credit must stay within the pool");
}

#[test]
fn overflow_is_rejected_instead_of_wrapping() {
    let env = Env::default();
    let (_admin, token, cid, client) = setup(&env);
    let owner = Address::generate(&env);
    client.register(&1, &owner);
    // A pool holding the largest i128 makes total + amount overflowable while
    // the pool balance itself is still a valid i128.
    mint(&env, &token, &cid, i128::MAX);

    client.reconcile(&1, &1);
    assert_eq!(client.total_credit(), 1);

    assert_eq!(
        client.try_reconcile(&1, &i128::MAX),
        Err(Ok(Error::MathOverflow))
    );
    assert_eq!(client.total_credit(), 1);
    assert_eq!(client.credit_of(&1), 1);
}

#[test]
fn partial_withdrawal_refreshes_ttl() {
    let env = Env::default();
    let (_admin, token, cid, client) = setup_short_ttl(&env);
    let owner = Address::generate(&env);
    let payer = Address::generate(&env);
    mint(&env, &token, &payer, 1_000);
    client.register(&7, &owner);
    client.deposit(&payer, MuxedAddress::new(cid.clone(), 7), &500);

    env.ledger().set_sequence_number(50_000);

    // Read TTLs through storage directly: calling a Myriad getter would extend them.
    let instance_before = env.as_contract(&cid, || env.storage().instance().get_ttl());
    let owner_before = env.as_contract(&cid, || {
        env.storage().persistent().get_ttl(&DataKey::Owner(7))
    });
    let credit_before = env.as_contract(&cid, || {
        env.storage().persistent().get_ttl(&DataKey::Credit(7))
    });

    client.withdraw(&7, &300);

    let instance_after = env.as_contract(&cid, || env.storage().instance().get_ttl());
    let owner_after = env.as_contract(&cid, || {
        env.storage().persistent().get_ttl(&DataKey::Owner(7))
    });
    let credit_after = env.as_contract(&cid, || {
        env.storage().persistent().get_ttl(&DataKey::Credit(7))
    });

    assert!(
        instance_after > instance_before,
        "instance TTL not refreshed: {} -> {}",
        instance_before,
        instance_after
    );
    assert!(
        owner_after > owner_before,
        "owner TTL not refreshed: {} -> {}",
        owner_before,
        owner_after
    );
    assert!(
        credit_after > credit_before,
        "credit TTL not refreshed: {} -> {}",
        credit_before,
        credit_after
    );
    assert!(instance_after >= 90_000, "instance TTL {}", instance_after);
    assert!(owner_after >= 90_000, "owner TTL {}", owner_after);
    assert!(credit_after >= 90_000, "credit TTL {}", credit_after);

    assert_eq!(client.credit_of(&7), 200);
    assert_eq!(client.total_credit(), 200);
    assert_eq!(client.pooled(), 200);

    // remaining credit is still withdrawable
    client.withdraw(&7, &200);
    assert_eq!(client.credit_of(&7), 0);
    assert_eq!(balance(&env, &token, &owner), 500);
}

#[test]
fn owner_of_read_refreshes_instance_and_owner_ttl() {
    let env = Env::default();
    let (_admin, token, cid, client) = setup_short_ttl(&env);
    let owner = Address::generate(&env);
    let payer = Address::generate(&env);
    mint(&env, &token, &payer, 1_000);
    client.register(&7, &owner);
    client.deposit(&payer, MuxedAddress::new(cid.clone(), 7), &500);

    env.ledger().set_sequence_number(50_000);
    let instance_before = env.as_contract(&cid, || env.storage().instance().get_ttl());
    let owner_before = env.as_contract(&cid, || {
        env.storage().persistent().get_ttl(&DataKey::Owner(7))
    });
    let credit_before = env.as_contract(&cid, || {
        env.storage().persistent().get_ttl(&DataKey::Credit(7))
    });

    assert_eq!(client.owner_of(&7), Some(owner));

    let instance_after = env.as_contract(&cid, || env.storage().instance().get_ttl());
    let owner_after = env.as_contract(&cid, || {
        env.storage().persistent().get_ttl(&DataKey::Owner(7))
    });
    let credit_after = env.as_contract(&cid, || {
        env.storage().persistent().get_ttl(&DataKey::Credit(7))
    });
    assert!(
        instance_after > instance_before,
        "instance TTL not refreshed: {} -> {}",
        instance_before,
        instance_after
    );
    assert!(
        owner_after > owner_before,
        "owner TTL not refreshed: {} -> {}",
        owner_before,
        owner_after
    );
    assert!(
        credit_after > credit_before,
        "credit TTL not refreshed with owner read: {} -> {}",
        credit_before,
        credit_after
    );
}

#[test]
fn credit_of_read_refreshes_instance_and_credit_ttl() {
    let env = Env::default();
    let (_admin, token, cid, client) = setup_short_ttl(&env);
    let owner = Address::generate(&env);
    let payer = Address::generate(&env);
    mint(&env, &token, &payer, 1_000);
    client.register(&7, &owner);
    client.deposit(&payer, MuxedAddress::new(cid.clone(), 7), &500);

    env.ledger().set_sequence_number(50_000);
    let instance_before = env.as_contract(&cid, || env.storage().instance().get_ttl());
    let credit_before = env.as_contract(&cid, || {
        env.storage().persistent().get_ttl(&DataKey::Credit(7))
    });
    let owner_before = env.as_contract(&cid, || {
        env.storage().persistent().get_ttl(&DataKey::Owner(7))
    });

    assert_eq!(client.credit_of(&7), 500);

    let instance_after = env.as_contract(&cid, || env.storage().instance().get_ttl());
    let credit_after = env.as_contract(&cid, || {
        env.storage().persistent().get_ttl(&DataKey::Credit(7))
    });
    let owner_after = env.as_contract(&cid, || {
        env.storage().persistent().get_ttl(&DataKey::Owner(7))
    });
    assert!(
        instance_after > instance_before,
        "instance TTL not refreshed: {} -> {}",
        instance_before,
        instance_after
    );
    assert!(
        credit_after > credit_before,
        "credit TTL not refreshed: {} -> {}",
        credit_before,
        credit_after
    );
    assert!(
        owner_after > owner_before,
        "owner TTL not refreshed with credit read: {} -> {}",
        owner_before,
        owner_after
    );
}

#[test]
fn orphaned_credit_cannot_be_rebound() {
    let env = Env::default();
    let (_admin, token, cid, client) = setup(&env);
    let owner = Address::generate(&env);
    let new_owner = Address::generate(&env);
    let payer = Address::generate(&env);
    mint(&env, &token, &payer, 1_000);
    client.register(&7, &owner);
    client.deposit(&payer, MuxedAddress::new(cid.clone(), 7), &500);

    // Simulate an owner entry that expired while the credit entry stayed live.
    env.as_contract(&cid, || {
        env.storage().persistent().remove(&DataKey::Owner(7))
    });

    assert_eq!(client.owner_of(&7), None);
    assert_eq!(client.credit_of(&7), 500);
    assert_eq!(
        client.try_register(&7, &new_owner),
        Err(Ok(Error::OrphanedCredit))
    );
    assert_eq!(client.owner_of(&7), None);
    assert_eq!(client.credit_of(&7), 500);
    assert_eq!(client.try_withdraw(&7, &1), Err(Ok(Error::UnknownId)));
}
