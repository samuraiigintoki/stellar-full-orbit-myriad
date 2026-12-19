#![cfg(test)]

use super::*;
use soroban_sdk::testutils::{Address as _, MuxedAddress as _};
use soroban_sdk::{token, Address, Env, MuxedAddress};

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
    let payer = Address::generate(&env);
    mint(&env, &token, &payer, 1_000);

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
fn reconcile_attributes_a_plain_send_within_the_pool() {
    let env = Env::default();
    let (_admin, token, cid, client) = setup(&env);
    let payer = Address::generate(&env);
    mint(&env, &token, &payer, 1_000);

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
fn total_credit_tracks_the_true_sum_and_stays_within_the_pool() {
    let env = Env::default();
    let (_admin, token, cid, client) = setup(&env);
    let alice = Address::generate(&env);
    let owner = Address::generate(&env);
    mint(&env, &token, &alice, 2_000);

    client.register(&1, &owner);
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
