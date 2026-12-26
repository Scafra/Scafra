<?php

use App\Http\Controllers\Products;
use Illuminate\Support\Facades\Route;

Route::get('/json/{name}', [Products::class, 'json']);
Route::get('/products/{id}', [Products::class, 'read'])->whereNumber('id');
Route::put('/products/{id}/stock', [Products::class, 'write'])->whereNumber('id');
Route::get('/page', [Products::class, 'page']);
Route::get('/me', [Products::class, 'me'])->middleware('auth:jwt');
