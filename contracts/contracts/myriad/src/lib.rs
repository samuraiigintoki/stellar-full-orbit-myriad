//! Myriad — one contract, a million deposit addresses.
//!
//! Every user of a custodian gets their own deposit address `W(myriad, id)` — a
//! Protocol 30 (CAP-84) muxed *contract* address. A deposit is an ordinary token
//! transfer addressed to that `W…` address: the Stellar Asset Contract strips the
//! id, credits this contract, and reports the id in the `transfer` event. Myriad
//! keeps each id's credited balance on-chain, so the id's owner can withdraw it and
//! the operator never has to move money on anyone's behalf.
//!
//! Two ways funds arrive, both carrying the id:
//! - `deposit(from, to, amount)` — the payer calls Myriad; the id is a function
//!   argument, so the credit is applied on-chain in the same transaction.
//! - a plain send straight to the `W…` address — no contract code runs; the id is
//!   only in the SAC event, so the operator attributes it with `reconcile`, bounded
//!   by what the pool actually holds.
#![no_std]

use soroban_sdk::{
    contract, contracterror, contractevent, contractimpl, contracttype, token, Address, Env,
    MuxedAddress,
};

/// Ledgers are ~5s. Extend persistent entries to roughly a month on every write.
const TTL_THRESHOLD: u32 = 100_000;
const TTL_EXTEND_TO: u32 = 500_000;

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Error {
    AlreadyInitialized = 1,
    NotInitialized = 2,
    BadAmount = 3,
    /// The muxed address does not point at this contract.
    NotMyriad = 4,
    /// A plain address was passed where a `W…` deposit address is required.
    NoId = 5,
    /// No owner is registered for this id.
    UnknownId = 6,
    /// The id already belongs to a different owner.
    IdTaken = 7,
    /// The withdrawal exceeds the credited balance.
    InsufficientCredit = 8,
    /// Reconciling would allocate more than the pool holds.
    OverAllocated = 9,
    /// The credit arithmetic would overflow or underflow an i128.
    MathOverflow = 10,
    /// The id has credited funds but no live owner; registering a new owner would
    /// hand over funds the previous owner never withdrew.
    OrphanedCredit = 11,
}

#[contracttype]
#[derive(Clone)]
pub struct Config {
    pub admin: Address,
    pub token: Address,
}

#[contracttype]
#[derive(Clone)]
pub enum DataKey {
    Config,
    TotalCredit,
    Owner(u64),
    Credit(u64),
}

/// Emitted when `from` pays `amount` into id `id` through `deposit`.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Deposit {
    #[topic]
    pub id: u64,
    pub from: Address,
    pub amount: i128,
}

/// Emitted when id `id`'s owner withdraws `amount`.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Withdraw {
    #[topic]
    pub id: u64,
    pub owner: Address,
    pub amount: i128,
}

/// Emitted when the operator attributes `amount` to id `id`.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Reconcile {
    #[topic]
    pub id: u64,
    pub amount: i128,
}

#[contract]
pub struct Myriad;

#[contractimpl]
impl Myriad {
    pub fn init(env: Env, admin: Address, token: Address) -> Result<(), Error> {
        if env.storage().instance().has(&DataKey::Config) {
            return Err(Error::AlreadyInitialized);
        }
        env.storage()
            .instance()
            .set(&DataKey::Config, &Config { admin, token });
        env.storage().instance().set(&DataKey::TotalCredit, &0i128);
        Self::extend_instance(&env);
        Ok(())
    }

    pub fn config(env: Env) -> Result<Config, Error> {
        Self::cfg(&env)
    }

    /// The token this pool holds.
    pub fn token(env: Env) -> Result<Address, Error> {
        Ok(Self::cfg(&env)?.token)
    }

    /// Point a deposit id at the address that may withdraw it. The operator assigns
    /// deposit addresses in v1; ownership is enforced on-chain at withdrawal.
    pub fn register(env: Env, id: u64, owner: Address) -> Result<(), Error> {
        let cfg = Self::cfg(&env)?;
        cfg.admin.require_auth();
        if let Some(existing) = Self::owner(env.clone(), id) {
            if existing != owner {
                return Err(Error::IdTaken);
            }
        } else if Self::credit(env.clone(), id) != 0 {
            return Err(Error::OrphanedCredit);
        }
        env.storage().persistent().set(&DataKey::Owner(id), &owner);
        Self::extend_persistent(&env, id);
        Ok(())
    }

    pub fn owner_of(env: Env, id: u64) -> Option<Address> {
        Self::extend_instance(&env);
        Self::owner(env, id)
    }

    pub fn credit_of(env: Env, id: u64) -> i128 {
        Self::extend_instance(&env);
        Self::credit(env, id)
    }

    /// The whole pool's token balance.
    pub fn pooled(env: Env) -> Result<i128, Error> {
        let cfg = Self::cfg(&env)?;
        Ok(token::TokenClient::new(&env, &cfg.token).balance(&env.current_contract_address()))
    }

    /// Sum of every id's credited balance.
    pub fn total_credit(env: Env) -> Result<i128, Error> {
        let _ = Self::cfg(&env)?;
        Ok(env
            .storage()
            .instance()
            .get::<DataKey, i128>(&DataKey::TotalCredit)
            .unwrap_or(0))
    }

    /// Move `amount` from `from` into the pool, credited to the id in `to`.
    ///
    /// `to` must be `W(this contract, id)`; otherwise a caller could tag a deposit
    /// with an id belonging to some other contract. The transfer itself is the SAC
    /// `transfer`, so its event carries `to_muxed_id` for any indexer.
    pub fn deposit(env: Env, from: Address, to: MuxedAddress, amount: i128) -> Result<u64, Error> {
        if amount <= 0 {
            return Err(Error::BadAmount);
        }
        if to.address() != env.current_contract_address() {
            return Err(Error::NotMyriad);
        }
        let id = to.id().ok_or(Error::NoId)?;
        from.require_auth();
        let cfg = Self::cfg(&env)?;
        if Self::owner(env.clone(), id).is_none() {
            return Err(Error::UnknownId);
        }
        token::TokenClient::new(&env, &cfg.token).transfer(&from, &to, &amount);
        Self::add_credit(&env, id, amount)?;
        Deposit { id, from, amount }.publish(&env);
        Ok(id)
    }

    /// The id's owner withdraws its credited balance.
    pub fn withdraw(env: Env, id: u64, amount: i128) -> Result<(), Error> {
        if amount <= 0 {
            return Err(Error::BadAmount);
        }
        let cfg = Self::cfg(&env)?;
        let owner = Self::owner(env.clone(), id).ok_or(Error::UnknownId)?;
        owner.require_auth();
        let credit = Self::credit(env.clone(), id);
        if credit < amount {
            return Err(Error::InsufficientCredit);
        }
        let remaining = credit.checked_sub(amount).ok_or(Error::MathOverflow)?;
        env.storage()
            .persistent()
            .set(&DataKey::Credit(id), &remaining);
        Self::sub_total(&env, amount)?;
        token::TokenClient::new(&env, &cfg.token).transfer(
            &env.current_contract_address(),
            MuxedAddress::from(owner.clone()),
            &amount,
        );
        Withdraw { id, owner, amount }.publish(&env);
        Ok(())
    }

    /// Attribute funds that arrived through a plain `W…` send — no contract code ran,
    /// so the credit was not applied automatically. Bounded by the pool's real
    /// balance, so the operator can never allocate money the pool does not hold.
    pub fn reconcile(env: Env, id: u64, amount: i128) -> Result<(), Error> {
        if amount <= 0 {
            return Err(Error::BadAmount);
        }
        let cfg = Self::cfg(&env)?;
        cfg.admin.require_auth();
        if Self::owner(env.clone(), id).is_none() {
            return Err(Error::UnknownId);
        }
        let total = env
            .storage()
            .instance()
            .get::<DataKey, i128>(&DataKey::TotalCredit)
            .unwrap_or(0);
        let pooled =
            token::TokenClient::new(&env, &cfg.token).balance(&env.current_contract_address());
        let allocated = total.checked_add(amount).ok_or(Error::MathOverflow)?;
        if allocated > pooled {
            return Err(Error::OverAllocated);
        }
        Self::add_credit(&env, id, amount)?;
        Reconcile { id, amount }.publish(&env);
        Ok(())
    }

    fn cfg(env: &Env) -> Result<Config, Error> {
        let cfg = env
            .storage()
            .instance()
            .get::<DataKey, Config>(&DataKey::Config)
            .ok_or(Error::NotInitialized)?;
        Self::extend_instance(env);
        Ok(cfg)
    }

    fn extend_instance(env: &Env) {
        env.storage()
            .instance()
            .extend_ttl(TTL_THRESHOLD, TTL_EXTEND_TO);
    }

    /// Keep `Owner(id)` and `Credit(id)` on the same expiry clock. Extending only
    /// the entry that was read lets one outlive the other: a live credit with an
    /// expired owner is unwithdrawable and, if rebound, payable to a new owner.
    fn extend_persistent(env: &Env, id: u64) {
        for key in [DataKey::Owner(id), DataKey::Credit(id)] {
            if env.storage().persistent().has(&key) {
                env.storage()
                    .persistent()
                    .extend_ttl(&key, TTL_THRESHOLD, TTL_EXTEND_TO);
            }
        }
    }

    fn owner(env: Env, id: u64) -> Option<Address> {
        let owner = env
            .storage()
            .persistent()
            .get::<DataKey, Address>(&DataKey::Owner(id))?;
        Self::extend_persistent(&env, id);
        Some(owner)
    }

    fn credit(env: Env, id: u64) -> i128 {
        let Some(credit) = env
            .storage()
            .persistent()
            .get::<DataKey, i128>(&DataKey::Credit(id))
        else {
            return 0;
        };
        Self::extend_persistent(&env, id);
        credit
    }

    fn add_credit(env: &Env, id: u64, amount: i128) -> Result<(), Error> {
        let credit = env
            .storage()
            .persistent()
            .get::<DataKey, i128>(&DataKey::Credit(id))
            .unwrap_or(0)
            .checked_add(amount)
            .ok_or(Error::MathOverflow)?;
        env.storage()
            .persistent()
            .set(&DataKey::Credit(id), &credit);
        Self::extend_persistent(env, id);
        let total = env
            .storage()
            .instance()
            .get::<DataKey, i128>(&DataKey::TotalCredit)
            .unwrap_or(0)
            .checked_add(amount)
            .ok_or(Error::MathOverflow)?;
        env.storage().instance().set(&DataKey::TotalCredit, &total);
        Self::extend_instance(env);
        Ok(())
    }

    fn sub_total(env: &Env, amount: i128) -> Result<(), Error> {
        let total = env
            .storage()
            .instance()
            .get::<DataKey, i128>(&DataKey::TotalCredit)
            .unwrap_or(0)
            .checked_sub(amount)
            .ok_or(Error::MathOverflow)?;
        env.storage().instance().set(&DataKey::TotalCredit, &total);
        Self::extend_instance(env);
        Ok(())
    }
}

mod test;
