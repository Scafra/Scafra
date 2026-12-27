<?php

namespace App;

use Firebase\JWT\JWT;
use Firebase\JWT\Key;
use Symfony\Component\DependencyInjection\Attribute\Autowire;
use Symfony\Component\Security\Core\Exception\BadCredentialsException;
use Symfony\Component\Security\Core\User\InMemoryUser;
use Symfony\Component\Security\Http\AccessToken\AccessTokenHandlerInterface;
use Symfony\Component\Security\Http\Authenticator\Passport\Badge\UserBadge;

final class Tokens implements AccessTokenHandlerInterface
{
    private Key $key;

    public function __construct(#[Autowire(env: 'JWT_SECRET')] string $secret)
    {
        $this->key = new Key($secret, 'HS256');
    }

    public function getUserBadgeFrom(#[\SensitiveParameter] string $accessToken): UserBadge
    {
        try {
            $claims = JWT::decode($accessToken, $this->key);
        } catch (\UnexpectedValueException|\DomainException|\InvalidArgumentException $error) {
            throw new BadCredentialsException('Invalid token.', previous: $error);
        }
        $roles = ['ROLE_USER', ...array_map(fn (string $role) => 'ROLE_'.strtoupper($role), $claims->roles ?? [])];

        return new UserBadge($claims->sub, fn () => new InMemoryUser($claims->sub, null, $roles));
    }
}
