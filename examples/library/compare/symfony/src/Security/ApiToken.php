<?php

namespace App\Security;

use Symfony\Component\DependencyInjection\Attribute\Autowire;
use Symfony\Component\Security\Core\Exception\BadCredentialsException;
use Symfony\Component\Security\Http\AccessToken\AccessTokenHandlerInterface;
use Symfony\Component\Security\Http\Authenticator\Passport\Badge\UserBadge;

/** Each token belongs to a user in `security.yaml`. */
class ApiToken implements AccessTokenHandlerInterface
{
    /** @param array<string, string> $tokens */
    public function __construct(#[Autowire(env: 'json:API_TOKENS')] private array $tokens)
    {
    }

    public function getUserBadgeFrom(string $accessToken): UserBadge
    {
        foreach ($this->tokens as $user => $token) {
            if (hash_equals($token, $accessToken)) {
                return new UserBadge($user);
            }
        }

        throw new BadCredentialsException();
    }
}
