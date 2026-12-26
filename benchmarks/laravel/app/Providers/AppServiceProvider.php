<?php

namespace App\Providers;

use Firebase\JWT\JWT;
use Firebase\JWT\Key;
use Illuminate\Auth\GenericUser;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\Auth;
use Illuminate\Support\ServiceProvider;

class AppServiceProvider extends ServiceProvider
{
    public function boot(): void
    {
        Auth::viaRequest('jwt', function (Request $request) {
            try {
                $claims = JWT::decode($request->bearerToken() ?? '', new Key(config('services.jwt.secret'), 'HS256'));
            } catch (\UnexpectedValueException|\DomainException|\InvalidArgumentException) {
                return null;
            }

            return new GenericUser(['id' => $claims->sub, 'name' => $claims->sub, 'roles' => $claims->roles ?? []]);
        });
    }
}
